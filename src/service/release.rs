//! Letting go of where an item was worked on, once nobody works on it any more.
//!
//! Every Herdr session numbers its tabs and panes from 1. What an item has in
//! another session therefore stays open: over here, its ids are those of somebody
//! else's tab. The human is told which session it is in, unless that has ended: then
//! nothing of the item is open any more.

use crate::config::{Config, WorkspaceMode, session_name};
use crate::domain::{Board, Item, Message, event_note};
use crate::herdr::Herdr;
use crate::store::{Store, StoreError};

use super::badges::{clear_item_badges, item_workspace_mode};
use super::board_pane::close_tab;
use super::leftovers::Leftovers;
use super::sessions::has_ended;
use super::worktree::mode_of_the_work_in;

/// The items whose tabs stay open because they are in another Herdr session.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LeftOpen {
    sessions: Vec<OtherSession>,
}

/// Another Herdr session, and the items that are released here and were worked on there.
#[derive(Debug, Clone, PartialEq, Eq)]
struct OtherSession {
    socket: String,
    /// Found out with its first item, and only then: a whole sprint can be from there.
    has_ended: bool,
    keys: Vec<String>,
}

impl LeftOpen {
    /// What `item` has open, if that is in another Herdr session.
    pub(super) fn of(herdr: &Herdr, store: &Store, item: &Item) -> Result<Self, StoreError> {
        let mut left_open = Self::default();
        if let Some(socket) = store.other_session_of_item(item.id)? {
            left_open.add(herdr, item, &socket);
        }
        Ok(left_open)
    }

    /// `socket` is that of the other session.
    pub(super) fn add(&mut self, herdr: &Herdr, item: &Item, socket: &str) {
        if item.workspace_id.is_none() && item.tab_id.is_none() && item.pane_id.is_none() {
            return;
        }
        let key = item.key.clone();
        match self.session(socket) {
            Some(session) => session.keys.push(key),
            None => self.sessions.push(OtherSession {
                socket: socket.to_string(),
                has_ended: has_ended(herdr, socket),
                keys: vec![key],
            }),
        }
    }

    pub fn append(&mut self, other: Self) {
        for session in other.sessions {
            match self.session(&session.socket) {
                Some(known) => known.keys.extend(session.keys),
                None => self.sessions.push(session),
            }
        }
    }

    fn session(&mut self, socket: &str) -> Option<&mut OtherSession> {
        let mut sessions = self.sessions.iter_mut();
        sessions.find(|session| session.socket == socket)
    }

    /// One message for each session that still exists.
    pub fn messages(&self) -> Vec<Message> {
        let sessions = self.sessions.iter().filter(|session| !session.has_ended);
        sessions
            .map(|session| {
                let template = match session.keys.len() {
                    1 => event_note::LEFT_OPEN,
                    _ => "the tabs of {} stay open in the Herdr session {}",
                };
                let name = session_name(&session.socket);
                Message::new(template, [session.keys.join(", "), name])
            })
            .collect()
    }
}

/// Remove the badges of `items` that are no longer worked on, and close the tabs
/// that they have in the board's shared workspace. `config` is that of this computer;
/// each item is released in the mode of its work, as its checks see it.
///
/// Best effort: what caused it must succeed even when Herdr is down.
pub fn release_items(
    herdr: &Herdr,
    store: &Store,
    board: &Board,
    items: &[Item],
    config: &Config,
) -> LeftOpen {
    let mut left_open = LeftOpen::default();
    for item in items {
        let mode = mode_of_the_work_in(store, board, config, item);
        release_item(herdr, store, item, mode, &mut left_open);
    }
    left_open
}

/// [`release_items`] for one of several items that come one after the other. `mode` is the
/// mode of this item's work, and `left_open` has what those before it left open.
pub fn release_item(
    herdr: &Herdr,
    store: &Store,
    item: &Item,
    mode: WorkspaceMode,
    left_open: &mut LeftOpen,
) {
    clear_item_badges(herdr, store, item, mode);
    release_managed_tab(herdr, store, item, mode, left_open);
}

/// Close the tab scrum created for an item when the shared workspace owns it, and have the programs
/// ended that its agent has left running.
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
        Ok(Some(socket)) => {
            left_open.add(herdr, item, &socket);
            return;
        }
        // It may be somebody else's.
        Err(_) => return,
    }
    if item_workspace_mode(store, item, configured) != WorkspaceMode::Shared {
        return;
    }
    let Some(tab_id) = item.tab_id.as_deref() else {
        return;
    };
    if let Ok(Some(board)) = store.board_by_id(item.board_id) {
        // First, because this may run in that tab.
        Leftovers::of_item(store, herdr, &board, item, &[], None).end();
    }
    let _ = close_tab(herdr, tab_id);
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixListener;

    use super::*;
    use crate::config::TEST_HERDR_BIN;
    use crate::service::moves::tests::new_item;
    use crate::test_fake::write_fake;

    /// Items with these tabs.
    fn items<const N: usize>(tabs: [Option<&str>; N]) -> [Item; N] {
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", None).unwrap();
        tabs.map(|tab| {
            let new = crate::domain::NewItem {
                tab_id: tab.map(str::to_string),
                ..new_item("work")
            };
            store.create_item(board.id, &new, None).expect("item")
        })
    }

    fn texts(left_open: &LeftOpen) -> Vec<String> {
        let messages = left_open.messages();
        messages.iter().map(ToString::to_string).collect()
    }

    /// Nobody can say whether these sessions exist, so they count as if they did.
    #[test]
    fn the_items_of_one_session_share_a_message() {
        let herdr = Herdr::new();
        let (work, main) = (
            "/home/me/herdr/sessions/work/herdr.sock",
            "/home/me/herdr/herdr.sock",
        );
        let items = items([Some("w7:t3"), None, Some("w7:t3"), Some("w7:t4")]);
        let mut left_open = LeftOpen::default();
        for (item, socket) in items.iter().zip([work, work, main]) {
            left_open.add(&herdr, item, socket);
        }
        let mut last = LeftOpen::default();
        last.add(&herdr, &items[3], work);
        left_open.append(last);
        assert_eq!(
            texts(&left_open),
            [
                "the tabs of S-1, S-4 stay open in the Herdr session work",
                "the tab of S-3 stays open in the Herdr session default",
            ]
        );
    }

    #[test]
    fn nothing_stays_open_in_a_session_that_has_ended() {
        let dir = tempfile::tempdir().expect("dir");
        let (herdr, calls) = (dir.path().join("herdr"), dir.path().join("calls"));
        let answer = r#"{"result":{"workspaces":[]}}"#;
        let script = format!(
            "#!/bin/sh\necho \"$*\" >> '{}'\necho '{answer}'\n",
            calls.display()
        );
        write_fake(&herdr, script);
        TEST_HERDR_BIN.set(herdr.to_string_lossy().into_owned());
        let herdr = Herdr::new();
        let [open, ended] = ["open.sock", "ended.sock"].map(|name| dir.path().join(name));
        let _listener = UnixListener::bind(&open).expect("listen");
        let [open, ended] = [open, ended].map(|path| path.to_string_lossy().into_owned());

        let mut left_open = LeftOpen::default();
        let items = items([Some("w7:t1"), Some("w7:t2"), Some("w7:t3"), Some("w7:t4")]);
        for (item, socket) in items.iter().zip([&ended, &ended, &open, &ended]) {
            left_open.add(&herdr, item, socket);
        }

        let hint = format!("the tab of S-3 stays open in the Herdr session {open}");
        assert_eq!(texts(&left_open), [hint]);
        let calls = std::fs::read_to_string(calls).expect("calls");
        assert_eq!(calls, "workspace list\n", "one answer is enough for all");
    }
}
