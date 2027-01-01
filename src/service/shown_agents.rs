//! How the agents on this computer are, for the copies of the boards that it shares. Only its Herdr
//! and its Check Queue know that, and another Machine has nothing but the copy. A sync takes down
//! how the agents are, and whoever makes the next copy has it say so.

use jiff::Timestamp;

use super::check_queue::CheckQueue;
use super::sessions::is_closed;
use crate::config::Config;
use crate::domain::{Board, CheckRound, CheckState};
use crate::store::{AgentStateUpdate, Store, StoreError};

/// Take down how the agents of this Herdr session are, which Herdr lists like this now. Only a
/// sync does this, one at a time, and only for a Shared Board: nobody else would read it.
pub(super) fn record(
    store: &mut Store,
    board: &Board,
    updates: &[AgentStateUpdate],
    config: &Config,
) -> Result<(), StoreError> {
    if store.shared_board(board.id)?.is_some() {
        store.record_seen_agents(board.id, updates, config.agent_test_limit())?;
    }
    Ok(())
}

/// Have the next copy of a board say how its agents and its checks are now, as far as it is not too
/// soon after the last time.
///
/// While Herdr does not run, no sync can say that its agents are gone, but this computer goes on
/// giving out copies. So this looks whether their sessions are still there.
pub(super) fn show(store: &mut Store, config: &Config, board_id: i64) -> anyhow::Result<()> {
    for session in store.sessions_of_seen_agents(board_id)? {
        if is_closed(&session) {
            store.record_ended_session(&session)?;
        }
    }
    let now = Timestamp::now();
    store.show_agents(board_id, now)?;

    let mut waiting: Vec<CheckRound> = store.current_checks(board_id)?.into_values().collect();
    waiting.retain(|round| round.state == CheckState::Pending && round.is_under_way());
    let queue = CheckQueue::read(store, config)?;
    if !waiting.is_empty() {
        queue.note_in(&mut waiting);
        store.show_places(&waiting, now)?;
    }
    let ahead = queue.acceptances_ahead(config);
    store.show_acceptances(board_id, &ahead, now)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::collections::HashMap;
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;

    use rusqlite::Connection;

    use super::super::agent_statuses;
    use super::super::joined_boards::open_copy;
    use super::super::joined_boards::tests::Joining;
    use super::super::shared_boards::tests::{add_item, let_a_minute_pass};
    use crate::config::socket_path;
    use crate::domain::{AgentStatus, Status};
    use crate::herdr::Agent;

    const PANE: &str = "w9:p1";

    /// The board that `mini` shows, whose item S-1 has an agent on the Main Machine `mac`. That is
    /// in a session that listens on a socket of its own, not in the one that the tests run in.
    struct AtWork {
        both: Joining,
        socket: PathBuf,
        session: Option<UnixListener>,
    }

    impl AtWork {
        fn new() -> Self {
            let mut both = Joining::new();
            let board = both.demo.id;
            add_item(&mut both.mac.store, &both.demo, "work");
            let store = &mut both.mac.store;
            store.move_item(board, "S-1", Status::Ready).expect("move");
            store
                .start_item_link(board, "S-1", "w9", PANE, None, "dev")
                .expect("start");
            let socket = both.mac.dir.path().join("herdr.sock");
            let session = Some(UnixListener::bind(&socket).expect("listen"));
            Self {
                both,
                socket,
                session,
            }
        }

        fn sql(&self, statement: &str, values: impl rusqlite::Params) {
            let path = self.both.mac.dir.path().join("scrum.db");
            let database = Connection::open(path).expect("open");
            database.execute(statement, values).expect(statement);
        }

        /// What a sync does in the session of the agent, while Herdr lists that like this.
        fn sync(&mut self, status: Option<&str>) {
            let agent = status.map(|status| AgentStateUpdate {
                pane_id: Some(PANE.to_string()),
                agent_name: None,
                status: AgentStatus::parse(status),
            });
            let agents: Vec<_> = agent.into_iter().collect();
            let is_in = "UPDATE seen_agent SET herdr_socket = ?1";
            self.sql(is_in, [socket_path().to_str().expect("UTF-8")]);
            record(
                &mut self.both.mac.store,
                &self.both.demo,
                &agents,
                &Config::default(),
            )
            .expect("record");
            self.sql(is_in, [self.socket.to_str().expect("UTF-8")]);
        }

        /// It is long ago that a copy said something new about the agent.
        fn time_passes(&self) {
            let age = "UPDATE shown_agent SET at = '2026-12-01T00:00:00Z'";
            self.sql(age, []);
        }

        /// What `mini` shows after the next step, and how many copies there have been.
        fn shown(&mut self) -> (Option<String>, usize) {
            let_a_minute_pass(&self.both.mac);
            self.both.check_in();
            let copy = open_copy(&self.both.mini.store, &self.both.joined);
            let copy = copy.expect("open").expect("a copy");
            // The agent in the same pane of `mini` is somebody else's.
            let other = Agent {
                pane_id: Some(PANE.to_string()),
                agent_status: Some("blocked".to_string()),
                ..Agent::default()
            };
            let statuses: HashMap<i64, String> =
                agent_statuses(&copy.store, &copy.board, &[other], &Config::default())
                    .expect("statuses");
            let copies = self.both.hub.copies("demo").len();
            (statuses.into_values().next(), copies)
        }
    }

    fn says(status: &str) -> Option<String> {
        Some(status.to_string())
    }

    #[test]
    fn another_machine_gets_the_states_but_not_a_copy_for_each_of_them() {
        let mut work = AtWork::new();
        assert_eq!(work.shown(), (None, 1));
        work.sync(Some("working"));
        assert_eq!(work.shown(), (says("working"), 2));
        // Nothing has changed.
        for _ in 0..3 {
            work.sync(Some("working"));
            assert_eq!(work.shown(), (says("working"), 2));
        }
        for status in ["idle", "working", "done", "working", "idle"] {
            work.sync(Some(status));
            assert_eq!(work.shown(), (says("working"), 2), "{status}");
        }
        // Without another sync: no event says that the time has come.
        work.time_passes();
        assert_eq!(work.shown(), (says("idle"), 3));
        assert_eq!(work.shown(), (says("idle"), 3));

        work.time_passes();
        work.sync(None);
        assert_eq!(work.shown(), (None, 4));
    }

    /// No sync can say so then.
    #[test]
    fn no_agent_works_on_while_herdr_does_not_run() {
        let mut work = AtWork::new();
        work.sync(Some("working"));
        assert_eq!(work.shown().0, says("working"));
        // Its socket stays when it is killed, and goes when it ends by itself.
        drop(work.session.take());
        work.time_passes();
        assert_eq!(work.shown().0, None);

        std::fs::remove_file(&work.socket).expect("remove");
        assert_eq!(work.shown().0, None);
        work.session = Some(UnixListener::bind(&work.socket).expect("listen"));
        assert_eq!(work.shown().0, None, "nobody has looked yet");
        work.time_passes();
        work.sync(Some("working"));
        assert_eq!(work.shown().0, says("working"));
    }

    #[test]
    fn nothing_is_taken_down_for_a_board_that_nobody_else_sees() {
        let mut work = AtWork::new();
        let store = &mut work.both.mac.store;
        store.unshare_board(work.both.demo.id).expect("unshare");
        let before = store.own_writes();
        work.sync(Some("working"));
        assert_eq!(work.both.mac.store.own_writes(), before);
    }
}
