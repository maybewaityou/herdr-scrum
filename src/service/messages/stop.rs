//! What the end of a Dispatch does on the Machine that has the item. The Main Machine says so
//! with a `stop` message.
//!
//! The Dispatch is over as soon as that has arrived, so what the agent still reports goes nowhere.
//! The agent itself is stopped by the same step, and by every later one until that has worked:
//! Herdr may not answer, or the agent may just be starting. The item is let go of only then.
//! If it is Done or cancelled, its worktree and its branch go as well, see [`clean_up`]. If it was
//! taken back, the Main Machine can want to know how far the work has come by then, see [`tell`].
//!
//! [`clean_up`]: crate::service::finished_elsewhere::clean_up
//! [`tell`]: crate::service::progress_back::tell
//!
//! No message comes any more once the board is not shared with this computer, or once the Hub
//! has revoked it. The Main Machine cannot wait for a report then, so that ends the Dispatch as
//! if it had taken the item back.

use anyhow::Context;

use crate::config::WorkspaceMode;
use crate::domain::dispatch::{ReceivedStep, StopPayload, StopReason};
use crate::domain::{Incoming, Item, Outcome};
use crate::herdr::{Herdr, HerdrError};
use crate::hub::Hub;
use crate::service::badges::clear_item_badges;
use crate::service::leftovers::Leftovers;
use crate::service::live_connection;
use crate::service::start::is_agent_of;
use crate::service::worktree::item_worktree_path;
use crate::store::{Handling, Store, StoreError};

/// The Main Machine ends a Dispatch.
pub(super) fn stop(message: &Incoming, handling: &Handling<'_>) -> Result<Outcome, StoreError> {
    let stop = serde_json::from_value(message.payload.clone());
    let Ok(StopPayload { reason, save, .. }) = stop else {
        return Ok(Outcome::NotUnderstood);
    };
    let Some(received) = handling.current_received(message)? else {
        let why = "this computer is the main machine of the board";
        return Ok(Outcome::Ignored(why.to_string()));
    };
    if save && reason == StopReason::TakenBack {
        handling.last_progress_is_wanted(&received)?;
    }
    handling.set_received_step(&received.id, ReceivedStep::Ended(reason))?;
    Ok(Outcome::Done)
}

/// An item whose agent could not be stopped.
#[derive(Debug)]
pub struct NotStopped {
    pub key: String,
    pub why: String,
}

/// Stop the agents of the items that were taken back, and put these back into Ready. Their
/// worktrees, their branches and all commits stay as they are.
///
/// Each call to Herdr is short, and there is only one if nobody has taken anything back lately.
pub(in crate::service) fn let_go(store: &mut Store) -> Result<Vec<NotStopped>, StoreError> {
    let mut not_stopped = Vec::new();
    let mut has_let_go = false;
    for item in store.items_to_let_go()? {
        match stop_agent(store, &item) {
            Ok(()) => {
                store.let_go_of_taken_back(item.id)?;
                has_let_go = true;
            }
            Err(error) => not_stopped.push(NotStopped {
                key: item.key,
                why: format!("{error:#}"),
            }),
        }
    }
    if has_let_go {
        // The item may have been dispatched again, which waits for this.
        live_connection::wake(store);
    }
    Ok(not_stopped)
}

/// Close the pane of the agent that works on an item, and have the programs ended that it has left
/// running. Whatever else is open in the workspace of its worktree stays; if that was all, Herdr
/// closes the workspace too.
pub(in crate::service) fn stop_agent(store: &Store, item: &Item) -> anyhow::Result<()> {
    if item.linked_to().is_none() {
        return Ok(());
    }
    let herdr = herdr_of(store, item)?;
    let leftovers = |panes: &[&str]| {
        let Some(board) = store.board_by_id(item.board_id)? else {
            return Ok(Leftovers::default());
        };
        let worktree = item_worktree_path(&board, item);
        let worktree = worktree.as_deref();
        Ok::<_, StoreError>(Leftovers::of_item(
            store, &herdr, &board, item, panes, worktree,
        ))
    };
    let agents = match herdr.agents() {
        Ok(list) => list.agents,
        // The agent has ended with its session.
        Err(error) if error.is_not_running() => {
            leftovers(&[])?.end();
            return Ok(());
        }
        Err(error) => return Err(error).context("look for the agent"),
    };
    clear_item_badges(&herdr, store, item, WorkspaceMode::Worktree);
    let its_own = agents.iter().filter(|agent| is_agent_of(agent, item));
    let panes: Vec<&str> = its_own.filter_map(|it| it.pane_id.as_deref()).collect();
    let leftovers = leftovers(&panes)?;
    for pane in panes {
        match herdr.pane_close(pane) {
            Err(error) if !is_gone(&error) => return Err(error).context("close its pane"),
            _ => {}
        }
    }
    leftovers.end();
    Ok(())
}

/// The Herdr session that an item is worked on in. The Background Timer may belong to another.
pub(in crate::service) fn herdr_of(store: &Store, item: &Item) -> Result<Herdr, StoreError> {
    Ok(match store.other_session_of_item(item.id)? {
        Some(socket) => Herdr::in_session(&socket),
        None => Herdr::new(),
    })
}

fn is_gone(error: &HerdrError) -> bool {
    error.is_not_found() || error.is_not_running()
}

/// End the Dispatches of the boards that `me`, this computer, does not take part in any more.
/// Their `stop` messages cannot come: the Hub has dropped them.
pub(in crate::service) fn end_unshared(
    store: &mut Store,
    hub: &Hub,
    me: &str,
) -> anyhow::Result<()> {
    let open = store.open_received()?;
    if open.is_empty() {
        return Ok(());
    }
    let boards = hub.boards()?;
    for received in open {
        let mut boards = boards.iter().filter(|board| board.id == received.board);
        if !boards.any(|board| board.has(me)) {
            store.end_received(&received.id)?;
        }
    }
    Ok(())
}

/// End all Dispatches to this computer and stop their agents, because it does not take part in
/// anything any more. Returns those that may still be at work.
pub(in crate::service) fn give_up_all(store: &mut Store) -> Result<Vec<NotStopped>, StoreError> {
    for received in store.open_received()? {
        store.end_received(&received.id)?;
    }
    let_go(store)
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::fs;

    use rusqlite::Connection;

    use crate::config::{Config, TEST_HERDR_BIN};
    use crate::domain::{Board, Status};
    use crate::service::hub::tests::{Computer, error};
    use crate::service::hub::{connect, disconnect, give_up_items, invite, revoke};
    use crate::service::joined_boards;
    use crate::service::shared_boards::tests::{add_item, main_machine};
    use crate::service::shared_boards::unshare;
    use crate::service::take_back::take_back;
    use crate::store::{NewJoin, link_in_session};
    use crate::test_dispatch::{PANE, TestDispatch, dispatched, received};
    use crate::test_hub::TestHub;
    use crate::test_script::write_script;

    const HERDR: &str = r#"#!/bin/sh
here="${0%/*}"
echo "$HERDR_SOCKET_PATH|$*" >> "$here/calls"
case "$(cat "$here/state")" in
  busy) echo '{"error":{"code":"busy","message":"try again"}}' >&2; exit 1 ;;
  ended) echo '{"error":{"code":"server_not_running","message":"no server"}}' >&2; exit 1 ;;
esac
case "$1 $2" in
  "agent list") echo '{"result":{"agents":[
    {"name":"scrum-demo-s-1","pane_id":"w1:p1"},{"name":"of the user","pane_id":"w1:p2"}]}}' ;;
  *) echo '{"result":{}}' ;;
esac
"#;

    /// S-1 of `mac` is at `mini`, whose agent is at work there.
    struct Pair {
        hub: TestHub,
        mac: Computer,
        mini: Computer,
        demo: Board,
        dispatch: TestDispatch,
    }

    impl Pair {
        fn new() -> Self {
            let hub = TestHub::start();
            let (mut mac, demo) = main_machine(&hub);
            let invitation = invite(&mut mac.store, "mini").expect("invite");
            let mut mini = Computer::new();
            connect(&mut mini.store, &invitation.code).expect("connect");
            let board = hub.join("demo", "mini");
            let main_machine_id = hub.machine_id("mac");
            let joins = NewJoin {
                hub_id: &board,
                slug: "demo",
                name: "Demo",
                main_machine_id: &main_machine_id,
                main_machine: "mac",
            };
            let joined = mini.store.join_board(None, mini.dir.path(), joins);
            let own = joined.expect("join").board_id;
            let own = mini.store.board_by_id(own).expect("look up");
            add_item(&mut mac.store, &demo, "work");
            add_item(&mut mini.store, &own.expect("a board"), "work");
            let database = |computer: &Computer| {
                Connection::open(computer.dir.path().join("scrum.db")).expect("open")
            };
            let dispatch = dispatched(&database(&mac), "S-1", "mini");
            received(&database(&mini), &dispatch);

            write_script(mini.dir.path().join("herdr"), HERDR);
            let pair = Self {
                hub,
                mac,
                mini,
                demo,
                dispatch,
            };
            pair.herdr("runs");
            let herdr = pair.mini.dir.path().join("herdr");
            TEST_HERDR_BIN.set(herdr.to_string_lossy().into_owned());
            pair
        }

        fn herdr(&self, state: &str) {
            fs::write(self.mini.dir.path().join("state"), state).expect("write");
        }

        /// The panes that were closed on `mini`, each with the session.
        fn closed(&self) -> Vec<(String, String)> {
            let calls = fs::read_to_string(self.mini.dir.path().join("calls"));
            let calls = calls.unwrap_or_default();
            let close = calls.lines().filter_map(|call| {
                let (session, args) = call.split_once('|')?;
                let pane = args.strip_prefix("pane close ")?;
                Some((session.to_string(), pane.to_string()))
            });
            close.collect()
        }

        fn take_back(&mut self) {
            let keys = [self.dispatch.key.clone()];
            let config = Config::default();
            take_back(&mut self.mac.store, &self.demo, &config, &keys).expect("take back");
            self.mac.check_in().expect("send");
        }

        fn there(&self) -> Item {
            let board = self.mini.store.joined_boards().expect("list")[0].board_id;
            let item = self.mini.store.get_item(board, &self.dispatch.key);
            item.expect("look up").expect("the item")
        }

        /// Whether `mini` has let go of the item, and nothing else has been closed there.
        fn has_let_go(&self) -> bool {
            let item = self.there();
            let is_free = item.status == Status::Ready && item.linked_to().is_none();
            assert!(is_free || item.pane_id.as_deref() == Some(PANE), "{item:?}");
            assert!(self.closed().iter().all(|(_, pane)| pane == PANE));
            is_free
        }
    }

    #[test]
    fn the_other_machine_stops_the_agent_and_nothing_else() {
        let mut pair = Pair::new();
        pair.mini.check_in().expect("nothing has happened yet");
        assert!(!pair.has_let_go() && pair.closed().is_empty());

        pair.take_back();
        pair.mini.check_in().expect("check in");

        assert!(pair.has_let_go());
        assert_eq!(pair.closed().len(), 1);
        assert!(pair.mini.store.open_received().expect("list").is_empty());
        let status = pair.mini.store.message_status().expect("status");
        assert_eq!((status.unsent, status.last_problem), (0, None));
        pair.mini.check_in().expect("check in");
        assert_eq!(pair.closed().len(), 1);
    }

    #[test]
    fn a_herdr_that_does_not_answer_is_asked_again_with_the_next_step() {
        let mut pair = Pair::new();
        pair.herdr("busy");
        pair.take_back();
        for _ in 0..2 {
            pair.mini.check_in().expect("check in");
            // The report of an agent that still works does not count.
            assert!(pair.mini.store.open_received().expect("list").is_empty());
            assert!(!pair.has_let_go());
        }
        pair.herdr("runs");
        pair.mini.check_in().expect("check in");
        assert!(pair.has_let_go());
    }

    #[test]
    fn an_agent_whose_session_has_ended_is_gone() {
        let mut pair = Pair::new();
        pair.herdr("ended");
        pair.take_back();
        pair.mini.check_in().expect("check in");
        assert!(pair.has_let_go() && pair.closed().is_empty());
    }

    /// The Background Timer belongs to the session in which it was installed.
    #[test]
    fn an_agent_in_another_session_is_stopped_there() {
        let mut pair = Pair::new();
        let session = "/sessions/other/herdr.sock";
        link_in_session(&pair.mini.store, pair.there().id, Some(session));
        pair.take_back();
        pair.mini.check_in().expect("check in");
        assert!(pair.has_let_go());
        assert_eq!(pair.closed(), [(session.to_string(), PANE.to_string())]);
    }

    /// The Hub drops the `stop` message together with the board.
    #[test]
    fn a_board_that_is_not_shared_any_more_ends_the_work_as_well() {
        let mut pair = Pair::new();
        let refused = error(unshare(&mut pair.mac.store, &pair.demo));
        for part in [
            "board demo cannot be unshared yet",
            "demo: S-1 (In Progress, on mini)",
            "herdr-scrum --board demo item take-back S-1",
        ] {
            assert!(refused.contains(part), "no {part:?} in {refused}");
        }
        assert_eq!(pair.hub.boards(), ["demo"]);

        pair.take_back();
        assert!(unshare(&mut pair.mac.store, &pair.demo).expect("unshare"));
        assert!(pair.hub.messages().is_empty(), "nobody has fetched it");
        pair.mini.check_in().expect("check in");
        assert!(pair.has_let_go());
    }

    #[test]
    fn a_machine_that_is_revoked_stops_its_agents() {
        let mut pair = Pair::new();
        let refused = error(revoke(&mut pair.mac.store, "mini"));
        assert!(refused.contains("mini cannot be revoked yet"), "{refused}");
        assert!(refused.contains("item take-back S-1"), "{refused}");
        assert_eq!(pair.hub.machines(), ["mac", "mini"]);

        pair.take_back();
        revoke(&mut pair.mac.store, "mini").expect("revoke");
        pair.herdr("busy");
        assert!(error(pair.mini.check_in()).contains("was revoked"));
        assert!(!pair.has_let_go());
        // It does not ask the hub any more, but goes on with that.
        pair.herdr("runs");
        assert_eq!(pair.mini.check_in().expect("check in"), None);
        assert!(pair.has_let_go());
        disconnect(&mut pair.mini.store).expect("disconnect");
    }

    #[test]
    fn another_machine_can_be_revoked_meanwhile() {
        let mut pair = Pair::new();
        invite(&mut pair.mac.store, "vps").expect("invite");
        revoke(&mut pair.mac.store, "vps").expect("revoke");
        assert_eq!(pair.hub.machines(), ["mac", "mini"]);
    }

    #[test]
    fn no_computer_disconnects_while_an_item_is_at_the_other_one() {
        let mut pair = Pair::new();
        let refused = error(disconnect(&mut pair.mac.store));
        assert!(
            refused.contains("this computer cannot disconnect yet")
                && refused.contains("herdr-scrum --board demo item take-back S-1"),
            "{refused}"
        );
        assert!(error(give_up_items(&mut pair.mac.store)).contains("take-back S-1"));

        let joined = pair.mini.store.joined_boards().expect("list").remove(0);
        for refused in [
            error(disconnect(&mut pair.mini.store)),
            error(joined_boards::leave(&mut pair.mini.store, &joined)),
        ] {
            assert!(
                refused.contains("demo: S-1; take them back on mac")
                    && refused.contains("herdr-scrum --board demo item take-back S-1")
                    && refused.contains("hub disconnect --force"),
                "{refused}"
            );
        }
        for computer in [&pair.mac, &pair.mini] {
            assert!(computer.store.hub().expect("hub").is_some());
        }
        assert_eq!(pair.hub.joined("demo"), ["mini"]);
        assert!(!pair.has_let_go());

        pair.take_back();
        pair.mini.check_in().expect("check in");
        joined_boards::leave(&mut pair.mini.store, &joined).expect("leave");
        for computer in [&mut pair.mac, &mut pair.mini] {
            disconnect(&mut computer.store).expect("disconnect");
        }
    }

    /// Its Main Machine has done both a moment ago, which the last step could not know.
    #[test]
    fn a_board_can_be_left_as_soon_as_nobody_shares_it() {
        let mut pair = Pair::new();
        pair.take_back();
        unshare(&mut pair.mac.store, &pair.demo).expect("unshare");
        let joined = pair.mini.store.joined_boards().expect("list").remove(0);
        joined_boards::leave(&mut pair.mini.store, &joined).expect("leave");
        pair.mini.check_in().expect("check in");
        assert_eq!(pair.closed().len(), 1);
    }

    /// Nobody can take anything back then.
    #[test]
    fn a_computer_can_give_up_the_items_of_a_main_machine_that_is_gone() {
        let mut pair = Pair::new();
        assert!(
            give_up_items(&mut pair.mini.store)
                .expect("give up")
                .is_empty()
        );
        assert!(pair.has_let_go());
        disconnect(&mut pair.mini.store).expect("disconnect");

        let mut pair = Pair::new();
        pair.herdr("busy");
        let left = give_up_items(&mut pair.mini.store).expect("give up");
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].key, "S-1");
        assert!(left[0].why.contains("try again"), "{}", left[0].why);
        disconnect(&mut pair.mini.store).expect("disconnect");
    }
}
