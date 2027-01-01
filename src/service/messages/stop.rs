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
use crate::service::herdr_runs::{recognize_link, running_agent};
use crate::service::hub::limit;
use crate::service::leftovers::Leftovers;
use crate::service::live_connection;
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
    /// The slug of its board, as its Main Machine calls it.
    pub board: String,
    pub key: String,
    pub why: String,
}

/// The slug of the board that an item is on, as its Main Machine calls it.
pub(in crate::service) fn board_slug(store: &Store, board_id: i64) -> Result<String, StoreError> {
    let board = match store.joined_board(board_id)? {
        Some(joined) => Some(joined.slug),
        None => store.board_by_id(board_id)?.map(|board| board.slug),
    };
    Ok(board.unwrap_or_default())
}

impl NotStopped {
    pub(in crate::service) fn new(
        store: &Store,
        item: Item,
        error: &anyhow::Error,
    ) -> Result<Self, StoreError> {
        Self::because(store, item, format!("{error:#}"))
    }

    /// The same with the reason already in words.
    pub(in crate::service) fn because(
        store: &Store,
        item: Item,
        why: String,
    ) -> Result<Self, StoreError> {
        Ok(Self {
            board: board_slug(store, item.board_id)?,
            key: item.key,
            why,
        })
    }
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
                store.let_go_of_taken_back(&[item.id])?;
                has_let_go = true;
            }
            Err(error) => not_stopped.push(NotStopped::new(store, item, &error)?),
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
///
/// The agent is the one that [`running_agent`] confirms as that of the item. Without a session on
/// record, that is the agent in the pane of the item, or one with the name of its agent when the
/// item has no pane, as before. When nothing confirms it, no pane is closed: another agent may
/// have taken its name or pane.
pub(in crate::service) fn stop_agent(store: &mut Store, item: &Item) -> anyhow::Result<()> {
    if item.linked_to().is_none() {
        return Ok(());
    }
    let herdr = herdr_of(store, item)?;
    let look = match running_agent(store, &herdr, item) {
        Ok(look) => look,
        // The agent has ended with its session.
        Err(error) if is_not_running(&error) => {
            let item = &recognize_link(store, &herdr, item)?;
            leftovers_of(store, &herdr, item, &[])?.end();
            return Ok(());
        }
        Err(error) => return Err(error.context("look for the agent")),
    };
    let item = &recognize_link(store, &herdr, item)?;
    clear_item_badges(&herdr, store, item, WorkspaceMode::Worktree);
    let agent = if let Some(same) = &look.same {
        Some(same)
    } else if look.session.is_none() && item.pane_id.is_none() {
        // Without a session on record, an item with no pane is still found by its agent's name.
        look.other.as_ref()
    } else {
        None
    };
    let panes: Vec<&str> = agent
        .into_iter()
        .filter_map(|it| it.pane_id.as_deref())
        .collect();
    let leftovers = leftovers_of(store, &herdr, item, &panes)?;
    for pane in panes {
        match herdr.pane_close(pane) {
            Err(error) if !is_gone(&error) => return Err(error).context("close its pane"),
            _ => {}
        }
    }
    leftovers.end();
    Ok(())
}

/// The programs that the agents of `item` have left, in `panes` or elsewhere. Look for them
/// before the panes are closed.
fn leftovers_of(
    store: &Store,
    herdr: &Herdr,
    item: &Item,
    panes: &[&str],
) -> anyhow::Result<Leftovers> {
    let Some(board) = store.board_by_id(item.board_id)? else {
        return Ok(Leftovers::default());
    };
    let worktree = item_worktree_path(&board, item);
    let worktree = worktree.as_deref();
    Ok(Leftovers::of_item(
        store, herdr, &board, item, panes, worktree,
    ))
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

fn is_not_running(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<HerdrError>()
        .is_some_and(HerdrError::is_not_running)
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
    // Looking for open Dispatches here may have taken longer than one request to the Hub may.
    // The list starts with a time of its own.
    let boards = hub.within(limit()).boards()?;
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
    end_all(store)?;
    let_go(store)
}

/// The same for somebody who stops the agents afterwards.
pub(in crate::service) fn end_all(store: &mut Store) -> Result<(), StoreError> {
    for received in store.open_received()? {
        store.end_received(&received.id)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::fs;
    use std::thread;
    use std::time::{Duration, Instant};

    use rusqlite::Connection;
    use serde_json::json;

    use crate::config::{Config, TEST_HERDR_BIN};
    use crate::domain::{Board, Status};
    use crate::service::finished_elsewhere::{self, CleanedUp};
    use crate::service::hub::tests::{Computer, error};
    use crate::service::hub::{
        connect, disconnect, disconnect_anyway, give_up_items, hold_steps_within, invite,
        lock_step, revoke,
    };
    use crate::service::joined_boards;
    use crate::service::shared_boards::tests::{add_item, main_machine};
    use crate::service::shared_boards::unshare;
    use crate::service::take_back::take_back;
    use crate::store::{NewJoin, link_in_session};
    use crate::test_dispatch::{AGENT, PANE, TestDispatch, dispatched, received};
    use crate::test_fake::write_fake;
    use crate::test_hub::TestHub;

    const HERDR: &str = r#"#!/bin/sh
here="${0%/*}"
echo "$HERDR_SOCKET_PATH|$*" >> "$here/calls"
case "$(cat "$here/state")" in
  busy) echo '{"error":{"code":"busy","message":"try again"}}' >&2; exit 1 ;;
  ended) echo '{"error":{"code":"server_not_running","message":"no server"}}' >&2; exit 1 ;;
esac
case "$(cat "$here/state") $*" in
  "slow pane close"*)
    touch "$here/closing"
    for _ in $(seq 400); do
      [ -e "$here/go-on" ] && break
      kill -0 @TESTS@ 2>/dev/null || exit 1
      sleep 0.05
    done ;;
  "stuck pane close w1:p3") echo '{"error":{"code":"busy","message":"try again"}}' >&2; exit 1 ;;
esac
case "$1 $2" in
  "agent list")
    if [ -f "$here/agents" ]; then
      cat "$here/agents"
    else
      echo '{"result":{"agents":[{"name":"scrum-demo-s-1","pane_id":"w1:p1"},{"name":"of the user","pane_id":"w1:p2"},{"name":"scrum-demo-s-2","pane_id":"w1:p3"}]}}'
    fi ;;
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

            let herdr = HERDR.replace("@TESTS@", &std::process::id().to_string());
            write_fake(mini.dir.path().join("herdr"), herdr);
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

        fn agents_are(&self, agents: serde_json::Value) {
            let list = json!({ "result": { "agents": agents } });
            fs::write(self.mini.dir.path().join("agents"), list.to_string()).expect("write");
        }

        /// Record `session` as that of the agent of S-1, which stays linked to its pane and name.
        fn linked_with_session(&mut self, session: &str) {
            let item = self.there();
            self.mini
                .store
                .link_item_with_session(
                    item.board_id,
                    &item.key,
                    None,
                    Some(PANE),
                    None,
                    Some(AGENT),
                    Some(session),
                )
                .expect("record the session");
        }

        /// The same, with the item linked to its agent by name only.
        fn linked_by_name_with_session(&mut self, session: &str) {
            let item = self.there();
            self.mini
                .store
                .unlink_item(item.board_id, &item.key)
                .expect("unlink");
            self.mini
                .store
                .link_item_with_session(
                    item.board_id,
                    &item.key,
                    None,
                    None,
                    None,
                    Some(AGENT),
                    Some(session),
                )
                .expect("record the session");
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

    /// S-1 at `mini` is Done or cancelled at its Main Machine, so its agent is to be stopped
    /// there. It is still at work.
    fn is_finished_but_at_work(pair: &Pair, reason: &str) {
        let end = format!("UPDATE received_dispatch SET step = 'ended', stop_reason = '{reason}'");
        let database = Connection::open(pair.mini.dir.path().join("scrum.db")).expect("open");
        database.execute(&end, []).expect("end");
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

    /// The same agent, under another name and in another pane, is still the one linked to the
    /// item: its session says so.
    #[test]
    fn the_same_agent_after_a_rename_and_a_move_is_stopped() {
        let mut pair = Pair::new();
        pair.linked_with_session("5f0c");
        pair.agents_are(json!([
            {"name": "helper", "pane_id": "w9:p4", "agent_session": {"value": "5f0c"}},
            {"name": "scrum-demo-s-1", "pane_id": "w9:p5", "agent_session": {"value": "9a1"}},
        ]));
        pair.take_back();
        pair.mini.check_in().expect("check in");

        let closed: Vec<String> = pair.closed().into_iter().map(|(_, pane)| pane).collect();
        assert_eq!(closed, ["w9:p4"]);
        let item = pair.there();
        assert_eq!((item.status, item.linked_to()), (Status::Ready, None));
    }

    /// Another agent that has the name of the linked one, with another session, is not stopped.
    #[test]
    fn another_agent_with_the_same_name_is_not_stopped() {
        let mut pair = Pair::new();
        pair.linked_by_name_with_session("5f0c");
        pair.agents_are(json!([
            {"name": "scrum-demo-s-1", "pane_id": "w9:p4", "agent_session": {"value": "9a1"}},
        ]));
        pair.take_back();
        pair.mini.check_in().expect("check in");

        assert!(pair.closed().is_empty(), "{:?}", pair.closed());
        assert!(pair.has_let_go());
    }

    /// Another agent that has taken the pane of the linked one, with another session, is not
    /// stopped.
    #[test]
    fn an_agent_in_the_reused_pane_is_not_stopped() {
        let mut pair = Pair::new();
        pair.linked_with_session("5f0c");
        pair.agents_are(json!([
            {"name": "of the user", "pane_id": "w1:p1", "agent_session": {"value": "9a1"}},
        ]));
        pair.take_back();
        pair.mini.check_in().expect("check in");

        assert!(pair.closed().is_empty(), "{:?}", pair.closed());
        assert!(pair.has_let_go());
    }

    /// Without a session on record, an item with no pane is still found by its agent's name.
    #[test]
    fn without_a_session_an_agent_without_a_pane_is_found_by_name() {
        let mut pair = Pair::new();
        let item = pair.there();
        pair.mini
            .store
            .unlink_item(item.board_id, &item.key)
            .expect("unlink");
        pair.mini
            .store
            .link_item_with_session(
                item.board_id,
                &item.key,
                None,
                None,
                None,
                Some(AGENT),
                None,
            )
            .expect("link by name");
        pair.agents_are(json!([
            {"name": "scrum-demo-s-1", "pane_id": "w9:p4"},
        ]));
        pair.take_back();
        pair.mini.check_in().expect("check in");

        let closed: Vec<String> = pair.closed().into_iter().map(|(_, pane)| pane).collect();
        assert_eq!(closed, ["w9:p4"]);
        let item = pair.there();
        assert_eq!((item.status, item.linked_to()), (Status::Ready, None));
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
        disconnect(&mut pair.mini.store, &Config::default()).expect("disconnect");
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
        let config = Config::default();
        let refused = error(disconnect(&mut pair.mac.store, &config));
        assert!(
            refused.contains("this computer cannot disconnect yet")
                && refused.contains("herdr-scrum --board demo item take-back S-1"),
            "{refused}"
        );
        assert!(error(give_up_items(&mut pair.mac.store, &config)).contains("take-back S-1"));

        let joined = pair.mini.store.joined_boards().expect("list").remove(0);
        for refused in [
            error(disconnect(&mut pair.mini.store, &config)),
            error(joined_boards::leave(&mut pair.mini.store, &joined, &config)),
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
        joined_boards::leave(&mut pair.mini.store, &joined, &config).expect("leave");
        for computer in [&mut pair.mac, &mut pair.mini] {
            disconnect(&mut computer.store, &config).expect("disconnect");
        }
    }

    /// Its Main Machine has done both a moment ago, which the last step could not know.
    #[test]
    fn a_board_can_be_left_as_soon_as_nobody_shares_it() {
        let mut pair = Pair::new();
        pair.take_back();
        unshare(&mut pair.mac.store, &pair.demo).expect("unshare");
        let joined = pair.mini.store.joined_boards().expect("list").remove(0);
        joined_boards::leave(&mut pair.mini.store, &joined, &Config::default()).expect("leave");
        pair.mini.check_in().expect("check in");
        assert_eq!(pair.closed().len(), 1);
    }

    /// Nobody can take anything back then.
    #[test]
    fn a_computer_can_give_up_the_items_of_a_main_machine_that_is_gone() {
        let config = Config::default();
        let mut pair = Pair::new();
        let given = give_up_items(&mut pair.mini.store, &config).expect("give up");
        assert!(given.not_stopped.is_empty() && given.finished.is_empty());
        assert!(pair.has_let_go());
        disconnect(&mut pair.mini.store, &config).expect("disconnect");

        let mut pair = Pair::new();
        pair.herdr("busy");
        // Also those that were already taken back.
        for _ in 0..2 {
            let given = give_up_items(&mut pair.mini.store, &config).expect("give up");
            let left = given.not_stopped;
            assert_eq!(left.len(), 1);
            assert_eq!((&*left[0].board, &*left[0].key), ("demo", "S-1"));
            assert!(left[0].why.contains("try again"), "{}", left[0].why);
        }
        assert!(!pair.has_let_go());
        disconnect_anyway(&mut pair.mini.store).expect("disconnect");
        // There is nothing left to refuse, although the agent is still there.
        for _ in 0..2 {
            let again = disconnect(&mut pair.mini.store, &config);
            assert!(again.expect("not connected").link.is_none());
        }
        assert_eq!(pair.mini.store.items_to_let_go().expect("list").len(), 1);
    }

    type End = fn(&mut Store) -> anyhow::Result<()>;

    /// The two ways in which `mini` ends its part, each with what it says when that is refused.
    const WAYS_OUT: [(End, &str); 2] = [
        (leave_demo, "board demo cannot be left yet"),
        (
            |store| disconnect(store, &Config::default()).map(|_| ()),
            "this computer cannot disconnect yet",
        ),
    ];

    fn leave_demo(store: &mut Store) -> anyhow::Result<()> {
        let joined = store.joined_boards()?.into_iter();
        let demo = { joined }.find(|joined| joined.slug == "demo");
        joined_boards::leave(store, &demo.expect("demo is joined"), &Config::default()).map(drop)
    }

    #[test]
    fn an_agent_that_is_still_at_work_is_stopped_before_the_connection_ends() {
        for (end, refused) in WAYS_OUT {
            let mut pair = Pair::new();
            pair.herdr("busy");
            pair.take_back();
            pair.mini.check_in().expect("check in");

            let why = error(end(&mut pair.mini.store));
            for part in [
                refused,
                "demo: S-1: look for the agent: ",
                "try again",
                "run this again once Herdr answers",
                "hub disconnect --force",
            ] {
                assert!(why.contains(part), "no {part:?} in {why}");
            }
            assert!(!pair.has_let_go());
            assert!(pair.mini.store.hub().expect("hub").is_some());
            assert_eq!(pair.mini.store.joined_boards().expect("list").len(), 1);
            assert_eq!(pair.hub.joined("demo"), ["mini"]);

            pair.herdr("runs");
            let board = pair.there().board_id;
            end(&mut pair.mini.store).expect("nobody is at work");
            assert_eq!(pair.closed().len(), 1);
            let item = pair.mini.store.get_item(board, "S-1").expect("look up");
            assert_eq!(item.expect("the item").status, Status::Ready);
            assert!(pair.mini.store.joined_boards().expect("list").is_empty());
        }
    }

    /// On a busy computer, stopping two agents can take longer than one request to the Hub
    /// may. `leave` gave the Hub no time again after that and said it did not answer although
    /// it was not asked. Leaving now asks the Hub with a time of its own.
    #[test]
    fn no_item_changes_as_long_as_one_agent_cannot_be_stopped() {
        for (end, refused) in WAYS_OUT {
            let mut pair = Pair::new();
            let board = pair.there().board_id;
            let own = pair.mini.store.board_by_id(board).expect("look up");
            add_item(&mut pair.mini.store, &own.expect("a board"), "more work");
            let second = TestDispatch {
                id: "0b0e5c1a-0000-4000-8000-000000000002".to_string(),
                key: "S-2".to_string(),
                ..pair.dispatch.clone()
            };
            let database = Connection::open(pair.mini.dir.path().join("scrum.db"));
            let database = database.expect("open");
            received(&database, &second);
            let link = "UPDATE item SET agent_name = 'scrum-demo-s-2', pane_id = 'w1:p3'
                        WHERE key = 'S-2'";
            database.execute(link, []).expect("link");
            for dispatch in [&pair.dispatch, &second] {
                pair.mini.store.end_received(&dispatch.id).expect("end");
            }
            let all = |store: &Store| {
                ["S-1", "S-2"].map(|key| {
                    let item = store.get_item(board, key).expect("look up");
                    let item = item.expect("the item");
                    let events = store.events_for_item(item.id).expect("events");
                    format!("{item:?} {events:?}")
                })
            };
            let before = all(&pair.mini.store);

            pair.herdr("stuck");
            let why = error(end(&mut pair.mini.store));
            assert!(
                why.contains(refused)
                    && why.contains("demo: S-2: close its pane: ")
                    && !why.contains("S-1"),
                "{why}"
            );
            assert_eq!(all(&pair.mini.store), before);
            assert_eq!(pair.hub.joined("demo"), ["mini"]);
            let panes = |pair: &Pair| pair.closed().into_iter().map(|(_, pane)| pane);
            assert!(panes(&pair).eq(["w1:p1", "w1:p3"]));

            pair.herdr("runs");
            end(&mut pair.mini.store).expect("nobody is at work");
            for key in ["S-1", "S-2"] {
                let item = pair.mini.store.get_item(board, key).expect("look up");
                let item = item.expect("the item");
                assert_eq!((item.status, item.linked_to()), (Status::Ready, None));
            }
        }
    }

    /// The hub accepts nothing from it any more, so only `mini` itself can end its part.
    #[test]
    fn a_revoked_machine_does_not_leave_its_agents_behind_either() {
        for (end, refused) in WAYS_OUT {
            let mut pair = Pair::new();
            pair.take_back();
            revoke(&mut pair.mac.store, "mini").expect("revoke");
            pair.herdr("busy");
            pair.mini.check_in().expect_err("revoked");
            let why = error(end(&mut pair.mini.store));
            assert!(
                why.contains(refused) && why.contains("demo: S-1: "),
                "{why}"
            );
            assert!(!pair.has_let_go());

            pair.herdr("runs");
            end(&mut pair.mini.store).expect("nobody is at work");
            assert_eq!(pair.closed().len(), 1);
        }
    }

    #[test]
    fn an_agent_of_another_board_does_not_keep_a_board_from_being_left() {
        let mut pair = Pair::new();
        pair.take_back();
        pair.mini.check_in().expect("check in");
        assert!(pair.has_let_go());

        // The hub does not know this board any more, which ends the dispatch.
        let shop = NewJoin {
            hub_id: "b_shop",
            slug: "shop",
            name: "Shop",
            main_machine_id: "m_vps",
            main_machine: "vps",
        };
        let repo = pair.mini.dir.path().join("shop");
        let joined = pair.mini.store.join_board(None, &repo, shop);
        let own = joined.expect("join").board_id;
        let own = pair.mini.store.board_by_id(own).expect("look up");
        for title in ["first", "second"] {
            add_item(&mut pair.mini.store, own.as_ref().expect("a board"), title);
        }
        let database = Connection::open(pair.mini.dir.path().join("scrum.db"));
        let dispatch = TestDispatch {
            id: "0b0e5c1a-0000-4000-8000-000000000002".to_string(),
            board: "b_shop".to_string(),
            main_machine: "m_vps".to_string(),
            key: "S-2".to_string(),
        };
        received(&database.expect("open"), &dispatch);
        pair.herdr("busy");
        pair.mini.check_in().expect("check in");
        assert_eq!(pair.mini.store.items_to_let_go().expect("list").len(), 1);

        leave_demo(&mut pair.mini.store).expect("nobody is at work on demo");
        assert_eq!(pair.mini.store.items_to_let_go().expect("list").len(), 1);
        let why = error(disconnect(&mut pair.mini.store, &Config::default()));
        assert!(why.contains("shop: S-2: ") && !why.contains("S-1"), "{why}");
    }

    #[test]
    fn finished_items_stop_their_agents_before_the_board_or_the_connection_ends() {
        for (end, _) in WAYS_OUT {
            for reason in ["done", "cancelled"] {
                let mut pair = Pair::new();
                is_finished_but_at_work(&pair, reason);
                let board = pair.there().board_id;
                end(&mut pair.mini.store).expect("cleaned up");
                assert_eq!(pair.closed().len(), 1, "{reason}");
                let item = pair.mini.store.get_item(board, "S-1").expect("look up");
                let item = item.expect("the item");
                let expected = match reason {
                    "done" => Status::Done,
                    _ => Status::Cancelled,
                };
                assert_eq!((item.status, item.linked_to()), (expected, None));
            }
        }
    }

    #[test]
    fn a_finished_item_whose_agent_cannot_be_stopped_changes_nothing_yet() {
        for (end, refused) in WAYS_OUT {
            let mut pair = Pair::new();
            is_finished_but_at_work(&pair, "done");
            let board = pair.there().board_id;
            pair.herdr("busy");
            let why = error(end(&mut pair.mini.store));
            for part in [
                refused,
                "demo: S-1: look for the agent: ",
                "try again",
                "run this again once Herdr answers",
                "hub disconnect --force",
            ] {
                assert!(why.contains(part), "no {part:?} in {why}");
            }
            let item = pair.mini.store.get_item(board, "S-1").expect("look up");
            let item = item.expect("the item");
            assert_eq!(item.status, Status::InProgress);
            assert_eq!(item.pane_id.as_deref(), Some(PANE));
            assert_eq!(pair.mini.store.joined_boards().expect("list").len(), 1);
            assert!(pair.mini.store.hub().expect("hub").is_some());
            assert_eq!(pair.hub.joined("demo"), ["mini"]);
            assert!(pair.closed().is_empty());

            pair.herdr("runs");
            end(&mut pair.mini.store).expect("nobody is at work");
            assert_eq!(pair.closed().len(), 1);
            let item = pair.mini.store.get_item(board, "S-1").expect("look up");
            let item = item.expect("the item");
            assert_eq!((item.status, item.linked_to()), (Status::Done, None));
            assert!(
                pair.mini
                    .store
                    .finished_elsewhere()
                    .expect("list")
                    .is_empty()
            );
        }
    }

    #[test]
    fn a_running_clean_up_keeps_the_board_and_the_connection() {
        for (end, refused) in WAYS_OUT {
            let mut pair = Pair::new();
            is_finished_but_at_work(&pair, "done");
            let board = pair.there().board_id;
            let cleaning = finished_elsewhere::hold(&pair.mini.store)
                .expect("lock")
                .expect("free");
            let why = error(end(&mut pair.mini.store));
            for part in [refused, "demo: S-1", "hub clean-up"] {
                assert!(why.contains(part), "no {part:?} in {why}");
            }
            assert!(pair.closed().is_empty());
            let item = pair.mini.store.get_item(board, "S-1").expect("look up");
            assert_eq!(item.expect("the item").status, Status::InProgress);
            drop(cleaning);
            end(&mut pair.mini.store).expect("cleaned up");
            assert_eq!(pair.closed().len(), 1);
        }
    }

    #[test]
    fn giving_up_finished_items_names_them_and_where_they_stay() {
        let mut pair = Pair::new();
        is_finished_but_at_work(&pair, "done");
        pair.herdr("busy");
        let given = give_up_items(&mut pair.mini.store, &Config::default()).expect("give up");
        assert!(given.not_stopped.is_empty());
        let [item] = &given.finished[..] else {
            panic!("one finished item");
        };
        assert_eq!((&*item.board, &*item.key), ("demo", "S-1"));
        let CleanedUp::NotYet(why) = &item.outcome else {
            panic!("its agent is at work: {:?}", item.outcome);
        };
        for part in ["look for the agent", "try again", "scrum/demo/s-1"] {
            assert!(why.contains(part), "no {part:?} in {why}");
        }
        disconnect_anyway(&mut pair.mini.store).expect("disconnect");
    }

    #[test]
    fn a_finished_item_of_another_board_does_not_stand_in_the_way_of_leaving() {
        let mut pair = Pair::new();
        is_finished_but_at_work(&pair, "done");
        let shop = NewJoin {
            hub_id: "b_shop",
            slug: "shop",
            name: "Shop",
            main_machine_id: "m_vps",
            main_machine: "vps",
        };
        let repo = pair.mini.dir.path().join("shop");
        let own = pair.mini.store.join_board(None, &repo, shop).expect("join");
        let own = pair.mini.store.board_by_id(own.board_id).expect("look up");
        let own = own.expect("a board");
        for title in ["first", "second"] {
            add_item(&mut pair.mini.store, &own, title);
        }
        let database = Connection::open(pair.mini.dir.path().join("scrum.db"));
        let database = database.expect("open");
        let dispatch = TestDispatch {
            id: "0b0e5c1a-0000-4000-8000-000000000002".to_string(),
            board: "b_shop".to_string(),
            main_machine: "m_vps".to_string(),
            key: "S-2".to_string(),
        };
        received(&database, &dispatch);
        let link = "UPDATE item SET agent_name = 'scrum-demo-s-2', pane_id = 'w1:p3' \
                    WHERE board_id = ?1 AND key = 'S-2'";
        database.execute(link, [own.id]).expect("link");
        let finish = "UPDATE received_dispatch SET step = 'ended', stop_reason = 'done' \
                      WHERE key = 'S-2'";
        database.execute(finish, []).expect("finish");

        pair.herdr("stuck");
        leave_demo(&mut pair.mini.store).expect("nobody is at work on shop");
        assert_eq!(pair.closed().len(), 1);
        assert_eq!(pair.closed()[0].1, PANE);
        let left = pair.mini.store.finished_elsewhere().expect("list");
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].0.key, "S-2");
        let shops = pair.mini.store.joined_boards().expect("list");
        assert_eq!(shops.len(), 1);
        assert_eq!(shops[0].slug, "shop");
    }

    /// The Live Connection has the `stop` message in its hands, and has yet to write down what it
    /// says. The command waits for that, and then cleans up.
    #[test]
    fn a_stop_that_is_just_being_handled_counts_before_the_board_or_the_connection_ends() {
        for (end, _) in WAYS_OUT {
            let mut pair = Pair::new();
            let board = pair.there().board_id;
            let path = pair.mini.dir.path().join("scrum.db");
            let step = lock_step(&pair.mini.store, Duration::ZERO);
            let step = step.expect("lock").expect("nobody else has it");
            let handles = thread::spawn(move || {
                // Long enough for a command that does not wait to be refused.
                thread::sleep(Duration::from_millis(100));
                let finish = "UPDATE received_dispatch SET step = 'ended', stop_reason = 'done'";
                let database = Connection::open(path).expect("open");
                database.execute(finish, []).expect("finish");
                drop(step);
            });
            end(&mut pair.mini.store).expect("cleaned up");
            handles.join().expect("the other process");
            assert_eq!(pair.closed().len(), 1);
            let item = pair.mini.store.get_item(board, "S-1").expect("look up");
            let item = item.expect("the item");
            assert_eq!((item.status, item.linked_to()), (Status::Done, None));
        }
    }

    /// Nobody would clean up after an item that comes and is finished when the command has
    /// already looked for such items. So no step can begin from then on, and after it the
    /// board is not joined any more.
    #[test]
    fn no_message_takes_effect_while_the_board_or_the_connection_ends() {
        for (end, _) in WAYS_OUT {
            let mut pair = Pair::new();
            pair.take_back();
            pair.herdr("busy");
            pair.mini
                .check_in()
                .expect("the agent is still to be stopped");
            let own = pair.there().board_id;
            let own = pair.mini.store.board_by_id(own).expect("look up");
            add_item(&mut pair.mini.store, &own.expect("a board"), "more work");

            // The command has looked for what is to be done once it closes the pane of S-1.
            pair.herdr("slow");
            let dir = pair.mini.dir.path().to_path_buf();
            let second = TestDispatch {
                id: "0b0e5c1a-0000-4000-8000-000000000002".to_string(),
                key: "S-2".to_string(),
                ..pair.dispatch.clone()
            };
            let other = thread::spawn(move || {
                let begun = Instant::now();
                while !dir.join("closing").exists() {
                    assert!(
                        begun.elapsed() < Duration::from_secs(20),
                        "no pane is closed"
                    );
                    thread::sleep(Duration::from_millis(5));
                }
                let store = Store::open(&dir.join("scrum.db")).expect("open");
                let step = lock_step(&store, Duration::ZERO).expect("lock");
                if step.is_some() {
                    // What the messages `start` and `stop` do, and the agent in between.
                    let database = Connection::open(dir.join("scrum.db")).expect("open");
                    received(&database, &second);
                    let finish = "UPDATE received_dispatch SET step = 'ended', stop_reason = 'done'
                                  WHERE key = 'S-2'";
                    database.execute(finish, []).expect("finish");
                }
                fs::write(dir.join("go-on"), "").expect("write");
                step.is_some()
            });
            end(&mut pair.mini.store).expect("nobody is at work");
            let could_begin = other.join().expect("the other process");
            let left = pair.mini.store.finished_elsewhere().expect("list");
            assert!(left.is_empty(), "nobody cleans up after {left:?}");
            assert!(!could_begin);
        }
    }

    /// The step of another process has a limit for each request, but a large copy takes many.
    #[test]
    fn a_step_that_does_not_end_keeps_the_board_and_the_connection() {
        let pair = Pair::new();
        let step = lock_step(&pair.mini.store, Duration::ZERO);
        let _step = step.expect("lock").expect("nobody else has it");
        let why = hold_steps_within(&pair.mini.store, "it cannot be left yet", Duration::ZERO);
        let why = error(why.map(drop));
        for part in ["it cannot be left yet, because", "run this again"] {
            assert!(why.contains(part), "no {part:?} in {why}");
        }
    }
}
