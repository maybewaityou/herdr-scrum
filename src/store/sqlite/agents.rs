//! Agent links, blocks and syncing item state from live agent panes.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use jiff::{SignedDuration, Timestamp};
use rusqlite::types::Type;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;

use super::agent_tests::{developer_tests, running_item_tests};
use super::boards::{BOARD_COLUMNS, map_board};
use super::dispatches::{NOT_DISPATCHED, guard_not_dispatched};
use super::error::StoreError;
use super::hand_over::goes_on_here;
use super::items::{ITEM_COLUMNS, map_item, query_item};
use super::received::is_started;
use super::rework::NewAgentLink;
use super::start_queue::end_queued_start;
use super::started_here::record_start_here;
use super::steps::end_round;
use super::transitions::{apply_transition, await_linked_agent};
use super::turns::{mark_known, mark_own};
use super::waiting::{developer_waits, has_waited_before};
use super::{Store, now_rfc3339};
use crate::config::socket_path;
use crate::domain::{
    AGENT_GONE, AGENT_WORKING, AgentLinkPayload, AgentRole, AgentStatus, AgentSyncDecision,
    AgentSyncPayload, BlockedBy, Board, CheckRound, EventKind, EventPayload, Item, ItemChecks,
    ItemFinalize, ItemReview, SettlesIn, Status, agent_stop_wait, agent_sync_transition,
    ensure_transition, waits_for_checks,
};

/// The agents of one Herdr session.
#[derive(Debug, Clone, Copy)]
pub(super) enum Agents<'a> {
    /// Those of this session, as Herdr lists them.
    Here(&'a [AgentStateUpdate]),
    /// None: the session with this socket is gone, and all of its agents with it. Those
    /// that are listed here can have the same panes and names.
    Gone(&'a str),
}

impl<'a> Agents<'a> {
    pub(super) fn listed(self) -> &'a [AgentStateUpdate] {
        match self {
            Self::Here(agents) => agents,
            Self::Gone(_) => &[],
        }
    }

    /// The socket of the session, for [`in_session`].
    pub(super) fn server(self) -> String {
        match self {
            Self::Here(_) => this_server(),
            Self::Gone(socket) => socket.to_string(),
        }
    }
}

/// The items of a board that the states of these agents can move. One that is dispatched is not
/// among them, although it has an agent: that is at another Machine, which says how it is.
pub(super) fn linked_items(
    conn: &Connection,
    board_id: i64,
    agents: Agents<'_>,
) -> Result<Vec<Item>, StoreError> {
    let theirs = in_session(LINK_SERVER);
    let mut stmt = conn.prepare(&format!(
        "SELECT {ITEM_COLUMNS} FROM item WHERE id IN (
           SELECT i.id FROM item i
           WHERE i.board_id = ?1 AND (i.pane_id IS NOT NULL OR i.agent_name IS NOT NULL)
             AND i.archived_at IS NULL AND {theirs} AND {NOT_DISPATCHED})
         ORDER BY id"
    ))?;
    let rows = stmt.query_map(params![board_id, agents.server(), this_server()], map_item)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// SQL: the Herdr server that the link of the item `i` is about, if it says so.
pub(super) const LINK_SERVER: &str = "(SELECT json_extract(e.payload_json, '$.herdr_socket')
                            FROM item_event e
                            WHERE e.item_id = i.id AND e.kind IN ('created', 'started', 'linked')
                            ORDER BY e.id DESC LIMIT 1)";

/// SQL: the event that has linked the item `i` to its agent, by which one link can be told from
/// the next.
pub(super) const LINK: &str = "(SELECT MAX(e.id) FROM item_event e
                            WHERE e.item_id = i.id AND e.kind IN ('created', 'started', 'linked'))";

/// The Herdr server that this process asks and starts agents on, also when it runs
/// outside Herdr.
pub(super) fn this_server() -> String {
    socket_path().to_string_lossy().into_owned()
}

/// SQL condition: the link of the item `i` can be about the Herdr server `?2`,
/// for which the caller passes [`this_server`]. What asks Herdr about an item,
/// or changes something there, needs it; what only shows the board must not
/// have it.
///
/// Every Herdr session is a server of its own and numbers its tabs and panes
/// from 1. An agent of another one is not listed here, which does not mean that
/// it is gone, and a tab with the same id is somebody else's.
pub(super) fn on_this_server() -> String {
    format!("?2 = COALESCE({LINK_SERVER}, ?2)")
}

/// [`on_this_server`] for the agent or the tab of a round of the item `i`. `socket`
/// is SQL for the Herdr server that the round has on record.
///
/// Without one, the round is taken to be where the item is: it is from an older
/// version, or nothing was started for it yet, which is then up to that server.
pub(super) fn round_on_this_server(socket: &str) -> String {
    format!("?2 = COALESCE({}, ?2)", round_server(socket))
}

/// SQL: the Herdr server that a round of the item `i` is on, if anything says so. `socket`
/// is as for [`round_on_this_server`].
pub(super) fn round_server(socket: &str) -> String {
    format!("COALESCE({socket}, {LINK_SERVER})")
}

/// SQL condition: `server` is the Herdr server `?2`, which need not be this one. What does
/// not say where it is counts as here, so the caller passes [`this_server`] as `?3`.
pub(super) fn in_session(server: &str) -> String {
    format!("?2 = COALESCE({server}, ?3)")
}

/// The Herdr session in the column `server` of a row, if that is another one than this.
pub(super) fn other_server(row: &Row<'_>) -> rusqlite::Result<Option<String>> {
    let server: Option<String> = row.get("server")?;
    Ok(server.filter(|server| *server != this_server()))
}

/// SQL: the kind of the agent that the link of the item `i` is about, if it says so. Events
/// of an older version and links to another agent by hand do not.
const LINK_KIND: &str = "(SELECT json_extract(e.payload_json, '$.agent_kind')
                          FROM item_event e
                          WHERE e.item_id = i.id AND e.kind IN ('created', 'started', 'linked')
                          ORDER BY e.id DESC LIMIT 1)";

/// SQL: the session that the agent of the link of the item `i` calls its own, if the link
/// recorded one.
const LINK_SESSION: &str = "(SELECT json_extract(e.payload_json, '$.agent_session')
                             FROM item_event e
                             WHERE e.item_id = i.id AND e.kind IN ('created', 'started', 'linked')
                             ORDER BY e.id DESC LIMIT 1)";

/// SQL condition: what is in Review is the work of the agent that `LINK_KIND` is about, even
/// if the item `i` has no link any more. A new agent for a Rework that could not start leaves
/// it like that. An agent from before the item was accepted, or back in Ready, is of an
/// earlier run.
const IN_REVIEW_AFTER_LINK: &str = "(i.status = 'review' AND NOT EXISTS (
                          SELECT 1 FROM item_event e
                          WHERE e.item_id = i.id
                            AND e.to_status IN ('backlog', 'ready', 'done', 'cancelled')
                            AND e.id > (SELECT MAX(link.id) FROM item_event link
                                        WHERE link.item_id = i.id
                                          AND link.kind IN ('created', 'started', 'linked'))))";

/// What is on record about an agent that works on an item or reviews it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedAgent {
    pub item_id: i64,
    /// Such as `claude`.
    pub kind: Option<String>,
    /// Its pane, if that can be in this Herdr session. Any other is somebody else's here.
    pub pane_id: Option<String>,
}

fn map_recorded(row: &Row<'_>) -> rusqlite::Result<RecordedAgent> {
    let kind: Option<String> = row.get(1)?;
    Ok(RecordedAgent {
        item_id: row.get(0)?,
        kind: kind.filter(|kind| !kind.is_empty()),
        pane_id: row.get(2)?,
    })
}

fn status_column(row: &Row<'_>, index: usize) -> rusqlite::Result<Status> {
    row.get::<_, String>(index)?.parse().map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(index, Type::Text, Box::new(error))
    })
}

pub(super) fn find_agent_update<'a>(
    item: &Item,
    updates: &'a [AgentStateUpdate],
) -> Option<&'a AgentStateUpdate> {
    find_agent(item.pane_id.as_deref(), item.agent_name.as_deref(), updates)
}

/// The one agent that is on record with this pane and this name. Two can match, one in the pane
/// and another one with the name. Then the one in the pane counts, in whatever order Herdr lists
/// them, so that all who ask mean the same one.
fn find_agent<'a>(
    pane_id: Option<&str>,
    name: Option<&str>,
    updates: &'a [AgentStateUpdate],
) -> Option<&'a AgentStateUpdate> {
    let in_pane = |it: &&AgentStateUpdate| pane_id.is_some() && it.pane_id.as_deref() == pane_id;
    let with_name = |it: &&AgentStateUpdate| name.is_some() && it.agent_name.as_deref() == name;
    let found = updates.iter().find(in_pane);
    found.or_else(|| updates.iter().find(with_name))
}

/// The Finalizer of a round, if it is among `updates`.
pub(super) fn find_finalizer<'a>(
    finalize: &ItemFinalize,
    updates: &'a [AgentStateUpdate],
) -> Option<&'a AgentStateUpdate> {
    find_agent(finalize.pane_id.as_deref(), Some(&finalize.agent), updates)
}

/// See [`Store::agents_waiting_for_tests`].
pub(super) fn waiting_for_tests(
    conn: &Connection,
    board_id: i64,
    updates: &[AgentStateUpdate],
    limit: SignedDuration,
) -> Result<Vec<(i64, i64)>, StoreError> {
    let mut tests = running_item_tests(conn, board_id, Timestamp::now(), limit)?;
    if tests.is_empty() {
        return Ok(tests);
    }
    let items = linked_items(conn, board_id, Agents::Here(updates))?.into_iter();
    let waiting = items.filter(|item| {
        let agent = find_agent_update(item, updates).map(|update| &update.status);
        waits_for_checks(item, agent, ItemChecks::Running)
    });
    let waiting: HashSet<i64> = waiting.map(|item| item.id).collect();
    tests.retain(|(item_id, _)| waiting.contains(item_id));
    Ok(tests)
}

/// Whether a request that comes from `caller_pane` is one of the item's own agent.
pub(super) fn is_own_agent(item: &Item, caller_pane: Option<&str>) -> bool {
    caller_pane.is_some() && caller_pane == item.pane_id.as_deref()
}

/// Whether a request that comes from `caller_pane` is one of an agent that works for a board, on
/// whatever item: a Developer Agent, or the Reviewer or the Finalizer of a round that goes on.
pub(super) fn is_any_agent(
    conn: &Connection,
    caller_pane: Option<&str>,
) -> Result<bool, StoreError> {
    let Some(pane) = caller_pane else {
        return Ok(false);
    };
    let linked = on_this_server();
    let reviews = round_on_this_server("r.herdr_socket");
    let merges = round_on_this_server("f.herdr_socket");
    let known = format!(
        "SELECT EXISTS (SELECT 1 FROM item i WHERE i.pane_id = ?1 AND {linked})
             OR EXISTS (SELECT 1 FROM item_review r JOIN item i ON i.id = r.item_id
                        WHERE r.reviewer_pane = ?1 AND r.state = 'pending' AND {reviews})
             OR EXISTS (SELECT 1 FROM item_finalize f JOIN item i ON i.id = f.item_id
                        WHERE f.pane_id = ?1 AND f.state = 'pending' AND {merges})"
    );
    Ok(conn.query_row(&known, params![pane, this_server()], |row| row.get(0))?)
}

/// Whether a request that comes from `caller_pane` shows that the item is no longer Waiting for
/// Approval: its own agent has got as far as running the command. See [`end_approval_wait`].
pub(super) fn has_got_approval(item: &Item, caller_pane: Option<&str>) -> bool {
    is_waiting_for_approval(item) && is_own_agent(item, caller_pane)
}

fn is_waiting_for_approval(item: &Item) -> bool {
    item.status == Status::Blocked && item.blocked_by == Some(BlockedBy::Agent)
}

/// Record that an item is no longer Waiting for Approval, if it is, and have `item` say so too.
///
/// An agent may need approval to run a command of the board, and a sync meanwhile
/// blocks the item for that. By the time the command runs the approval is over,
/// but no sync may have seen that yet: whoever carries out the command records it first.
pub(super) fn end_approval_wait(
    tx: &rusqlite::Transaction<'_>,
    item: &mut Item,
) -> Result<(), StoreError> {
    if !is_waiting_for_approval(item) {
        return Ok(());
    }
    let (to, kind) = (Status::InProgress, EventKind::AgentSync);
    apply_transition(tx, item, to, None, kind, Some(AGENT_WORKING))?;
    item.status = to;
    item.blocked_by = None;
    Ok(())
}

pub(super) fn clear_link(tx: &rusqlite::Transaction<'_>, item_id: i64) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE item
         SET workspace_id = NULL, pane_id = NULL, tab_id = NULL, agent_name = NULL,
             awaiting_agent_work = 0, agent_waiting_since = NULL
         WHERE id = ?1",
        params![item_id],
    )?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct AgentStateUpdate {
    pub pane_id: Option<String>,
    pub agent_name: Option<String>,
    pub status: AgentStatus,
}

impl AgentStateUpdate {
    /// Whether this is the Reviewer of that round.
    pub fn is_reviewer_of(&self, review: &ItemReview) -> bool {
        self.is(review.reviewer_pane.as_deref(), &review.reviewer_agent)
    }

    /// Whether this is the Finalizer of that round.
    pub fn is_finalizer_of(&self, finalize: &ItemFinalize) -> bool {
        self.is(finalize.pane_id.as_deref(), &finalize.agent)
    }

    /// Whether this is the agent that a round knows by its pane or its name.
    pub(super) fn is(&self, pane_id: Option<&str>, name: &str) -> bool {
        (pane_id.is_some() && self.pane_id.as_deref() == pane_id)
            || self.agent_name.as_deref() == Some(name)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentSyncChange {
    #[serde(skip)]
    pub board_id: i64,
    /// The event that records the change.
    #[serde(skip)]
    pub event_id: i64,
    pub key: String,
    pub from: Status,
    pub to: Status,
    pub agent_status: String,
    /// The other Machine that the agent is on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    /// Set if only the column of the item has changed and not its status, because this agent of
    /// an item in Review is Waiting for Approval, or is not any more.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting: Option<AgentRole>,
}

/// Have an item follow its agent, whose status is called `agent_status`, as was decided. The
/// agent is on this computer, unless it is on another `machine`.
pub(super) fn follow_agent(
    tx: &rusqlite::Transaction<'_>,
    item: &Item,
    agent_status: &str,
    decision: AgentSyncDecision,
    machine: Option<&str>,
) -> Result<Option<AgentSyncChange>, StoreError> {
    if decision.resume_work {
        tx.execute(
            "UPDATE item SET awaiting_agent_work = 0 WHERE id = ?1",
            params![item.id],
        )?;
    }
    let Some(transition) = decision.transition else {
        return match decision.waits {
            Some(waits) => developer_waits(tx, item, waits, agent_status, machine),
            None => Ok(None),
        };
    };
    let is_known = transition.to == Status::Blocked && has_waited_before(tx, item)?;
    let event_id = apply_transition(
        tx,
        item,
        transition.to,
        transition.blocked_by,
        EventKind::AgentSync,
        Some(transition.note),
    )?;
    // For `agent_changes_after`; the note does not tell done from idle. The human is told of
    // the machine as well.
    tx.execute(
        "UPDATE item_event SET payload_json = ?1 WHERE id = ?2",
        params![
            EventPayload::AgentSync(AgentSyncPayload {
                agent_status: agent_status.to_string(),
                machine: machine.map(str::to_string),
            })
            .to_json_for(EventKind::AgentSync),
            event_id
        ],
    )?;
    if is_known {
        mark_known(tx, event_id)?;
    }
    Ok(Some(AgentSyncChange {
        board_id: item.board_id,
        event_id,
        key: item.key.clone(),
        from: item.status,
        to: transition.to,
        agent_status: agent_status.to_string(),
        machine: machine.map(str::to_string),
        waiting: None,
    }))
}

impl Store {
    /// Whether the agent of an item can be one of the Herdr session that this
    /// process would ask. See `on_this_server`.
    pub fn is_in_this_session(&self, item_id: i64) -> Result<bool, StoreError> {
        Ok(self.other_session_of_item(item_id)?.is_none())
    }

    /// The Herdr session that the link of an item is about, by its socket, if that is
    /// another one than this process would ask. The ids of the link must not be used
    /// here then: they are those of somebody else's tab, pane and workspace.
    pub fn other_session_of_item(&self, item_id: i64) -> Result<Option<String>, StoreError> {
        self.other_session(
            &format!("SELECT {LINK_SERVER} FROM item i WHERE i.id = ?1"),
            item_id,
        )
    }

    /// The same for the Reviewer of a review round.
    pub fn other_session_of_review(&self, review_id: i64) -> Result<Option<String>, StoreError> {
        self.other_session(
            &format!(
                "SELECT COALESCE(r.herdr_socket, {LINK_SERVER})
                 FROM item_review r JOIN item i ON i.id = r.item_id WHERE r.id = ?1"
            ),
            review_id,
        )
    }

    /// The same for the Finalizer of a finalize round.
    pub fn other_session_of_finalize(
        &self,
        finalize_id: i64,
    ) -> Result<Option<String>, StoreError> {
        self.other_session(
            &format!(
                "SELECT COALESCE(f.herdr_socket, {LINK_SERVER})
                 FROM item_finalize f JOIN item i ON i.id = f.item_id WHERE f.id = ?1"
            ),
            finalize_id,
        )
    }

    pub(super) fn other_session(&self, query: &str, id: i64) -> Result<Option<String>, StoreError> {
        let session: Option<String> = self.conn.query_row(query, [id], |row| row.get(0))?;
        Ok(session.filter(|session| *session != this_server()))
    }

    /// The panes of the agents of a board that can be in this Herdr session, by the id
    /// of their item. The pane of any other item is somebody else's here.
    pub fn panes_in_this_session(&self, board_id: i64) -> Result<HashMap<i64, String>, StoreError> {
        let here = on_this_server();
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT i.id, i.pane_id FROM item i
             WHERE i.board_id = ?1 AND i.pane_id IS NOT NULL AND {here}"
        ))?;
        let rows = stmt.query_map(params![board_id, this_server()], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The agents that the items of a board are linked to, and for an item in Review without a
    /// link the one that did the work. That of an item at another Machine is of the kind that
    /// the item was dispatched with.
    pub fn recorded_agents(&self, board_id: i64) -> Result<Vec<RecordedAgent>, StoreError> {
        let here = on_this_server();
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT i.id, CASE WHEN d.id IS NULL THEN {LINK_KIND} ELSE d.agent END,
                    CASE WHEN d.id IS NULL AND {here} THEN i.pane_id END
             FROM item i
             LEFT JOIN dispatch d ON d.item_id = i.id AND d.ended_at IS NULL
             WHERE i.board_id = ?1
               AND (d.id IS NOT NULL OR i.pane_id IS NOT NULL OR i.agent_name IS NOT NULL
                    OR {IN_REVIEW_AFTER_LINK})"
        ))?;
        let agents = stmt.query_map(params![board_id, this_server()], map_recorded)?;
        Ok(agents.collect::<rusqlite::Result<_>>()?)
    }

    /// The Reviewers of a board that are at work.
    pub fn recorded_reviewers(&self, board_id: i64) -> Result<Vec<RecordedAgent>, StoreError> {
        let here = round_on_this_server("r.herdr_socket");
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT i.id, (SELECT json_extract(e.payload_json, '$.agent_kind') FROM item_event e
                           WHERE e.item_id = i.id AND e.kind = 'review_requested'
                           ORDER BY e.id DESC LIMIT 1),
                    CASE WHEN {here} THEN r.reviewer_pane END
             FROM item_review r JOIN item i ON i.id = r.item_id
             WHERE i.board_id = ?1 AND r.state = 'pending'"
        ))?;
        let reviewers = stmt.query_map(params![board_id, this_server()], map_recorded)?;
        Ok(reviewers.collect::<rusqlite::Result<_>>()?)
    }

    /// Record the branch an item's worktree is cut from and merged back into.
    pub fn record_base_branch(
        &mut self,
        board_id: i64,
        key: &str,
        base_branch: &str,
    ) -> Result<(), StoreError> {
        let tx = self.write_tx()?;
        let updated = tx.execute(
            "UPDATE item SET base_branch = ?1 WHERE board_id = ?2 AND key = ?3",
            params![base_branch, board_id, key],
        )?;
        if updated == 0 {
            return Err(StoreError::ItemNotFound(key.to_string()));
        }
        tx.commit()?;
        Ok(())
    }

    /// Record where the board has created the worktree of an item.
    pub fn record_worktree(&mut self, item_id: i64, path: &Path) -> Result<(), StoreError> {
        let tx = self.write_tx()?;
        tx.execute(
            "UPDATE item SET worktree_path = ?1 WHERE id = ?2",
            params![path.to_string_lossy(), item_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Where the board has created the worktree of an item, which may be gone by now. `None` if
    /// it has created none, or an older version has, which did not record it, and no agent was
    /// started in it since.
    pub fn recorded_worktree(&self, item_id: i64) -> Result<Option<PathBuf>, StoreError> {
        let path: Option<Option<String>> = self
            .conn
            .prepare_cached("SELECT worktree_path FROM item WHERE id = ?1")?
            .query_row([item_id], |row| row.get(0))
            .optional()?;
        Ok(path.flatten().map(PathBuf::from))
    }

    /// Whether an agent was ever started on an item, here or on another Machine.
    pub fn was_started(&self, item_id: i64) -> Result<bool, StoreError> {
        let started = "SELECT EXISTS (SELECT 1 FROM item_event WHERE item_id = ?1 AND kind = ?2)";
        let started = self
            .conn
            .prepare_cached(started)?
            .query_row(params![item_id, EventKind::Started.as_str()], |row| {
                row.get(0)
            })?;
        Ok(started)
    }

    /// Take down that a human has started an agent on a Ready item.
    pub fn start_item(
        &mut self,
        board_id: i64,
        key: &str,
        agent: NewAgentLink<'_>,
    ) -> Result<Item, StoreError> {
        self.link_started(board_id, key, agent, None)
    }

    /// Test helper: the same for a `claude`.
    #[cfg(test)]
    pub fn start_item_link(
        &mut self,
        board_id: i64,
        key: &str,
        workspace_id: &str,
        pane_id: &str,
        tab_id: Option<&str>,
        agent_name: &str,
    ) -> Result<Item, StoreError> {
        let agent = NewAgentLink {
            workspace_id,
            tab_id,
            pane_id,
            agent_name,
            kind: "claude",
            agent_session: None,
        };
        self.start_item(board_id, key, agent)
    }

    /// The same for an agent that was started because it was the turn of the item in the
    /// Start Queue. `turn` is its entry there; if a human has taken the item out of the
    /// queue, this fails with [`StoreError::LeftStartQueue`].
    pub fn start_queued_item(
        &mut self,
        board_id: i64,
        key: &str,
        agent: NewAgentLink<'_>,
        turn: i64,
    ) -> Result<Item, StoreError> {
        self.link_started(board_id, key, agent, Some(turn))
    }

    fn link_started(
        &mut self,
        board_id: i64,
        key: &str,
        agent: NewAgentLink<'_>,
        turn: Option<i64>,
    ) -> Result<Item, StoreError> {
        let NewAgentLink {
            workspace_id,
            tab_id,
            pane_id,
            agent_name,
            kind,
            agent_session,
        } = agent;
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        if item.status != Status::Ready {
            return Err(StoreError::ItemNotReady(item.column()));
        }
        ensure_transition(item.status, Status::InProgress)?;
        guard_not_dispatched(&tx, &item)?;
        end_queued_start(&tx, &item, turn)?;
        goes_on_here(&tx, item.id)?;

        let now = now_rfc3339();
        tx.execute(
            "UPDATE item
             SET workspace_id = ?1, pane_id = ?2, tab_id = ?3, agent_name = ?4,
                 status = 'in_progress', blocked_by = NULL, completed_at = NULL,
                 awaiting_agent_work = 0, updated_at = ?5
             WHERE id = ?6",
            params![workspace_id, pane_id, tab_id, agent_name, now, item.id],
        )?;
        end_round(&tx, item.id)?;
        tx.execute(
            "INSERT INTO item_event
               (item_id, at, kind, from_status, to_status, note, payload_json)
             VALUES (?1, ?2, 'started', ?3, 'in_progress', ?4, ?5)",
            params![
                item.id,
                now,
                item.status.as_str(),
                agent_name,
                EventPayload::AgentLink(AgentLinkPayload {
                    herdr_socket: this_server(),
                    agent_kind: Some(kind.to_string()),
                    agent_session: agent_session.map(str::to_string),
                })
                .to_json_for(EventKind::Started)
            ],
        )?;
        record_start_here(&tx, &item, turn, &now)?;
        is_started(&tx, &item, agent_name)?;

        tx.commit()?;
        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }

    /// The session that the agent of the link of an item calls its own, if the link recorded
    /// one.
    pub fn linked_agent_session(&self, item_id: i64) -> Result<Option<String>, StoreError> {
        let query = format!("SELECT {LINK_SESSION} FROM item i WHERE i.id = ?1");
        Ok(self.conn.query_row(&query, [item_id], |row| row.get(0))?)
    }

    /// Take down the session of the agents that run in the panes of linked items, for links
    /// that have none on record yet. `agents` pairs each pane with the session of the agent in
    /// it. What is already on record stays: it is what tells the agent of the item from another
    /// one that takes its pane or name later.
    pub fn record_linked_agent_sessions(
        &mut self,
        socket: &str,
        agents: &[(String, String)],
    ) -> Result<(), StoreError> {
        let tx = self.write_tx()?;
        let here = on_this_server();
        let find = format!(
            "SELECT e.id, e.kind, e.payload_json
             FROM item_event e JOIN item i ON i.id = e.item_id
             WHERE i.pane_id = ?1 AND e.kind IN ('created', 'started', 'linked')
               AND e.payload_json IS NOT NULL
               AND json_extract(e.payload_json, '$.agent_session') IS NULL
               AND {here}
             ORDER BY e.id DESC LIMIT 1"
        );
        for (pane, session) in agents {
            let found: Option<(i64, String, String)> = tx
                .query_row(&find, params![pane, socket], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })
                .optional()?;
            let Some((id, kind, payload)) = found else {
                continue;
            };
            let Some(kind) = EventKind::parse(&kind) else {
                continue;
            };
            let mut payload: AgentLinkPayload = serde_json::from_str(&payload)?;
            payload.agent_session = Some(session.clone());
            tx.execute(
                "UPDATE item_event SET payload_json = ?1 WHERE id = ?2",
                params![EventPayload::AgentLink(payload).to_json_for(kind), id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Link an item to what is in this Herdr session. What is not given stays as it
    /// is, unless the item was linked in another session.
    #[cfg(test)]
    pub fn link_item(
        &mut self,
        board_id: i64,
        key: &str,
        workspace_id: Option<&str>,
        pane_id: Option<&str>,
        tab_id: Option<&str>,
        agent_name: Option<&str>,
    ) -> Result<Item, StoreError> {
        self.link_item_with_session(
            board_id,
            key,
            workspace_id,
            pane_id,
            tab_id,
            agent_name,
            None,
        )
    }

    /// The same as [`Self::link_item`], with what the agent calls its session, as Herdr said
    /// it. Without one, the session of the same agent stays on record.
    #[allow(clippy::too_many_arguments)]
    pub fn link_item_with_session(
        &mut self,
        board_id: i64,
        key: &str,
        workspace_id: Option<&str>,
        pane_id: Option<&str>,
        tab_id: Option<&str>,
        agent_name: Option<&str>,
        agent_session: Option<&str>,
    ) -> Result<Item, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        let now = now_rfc3339();

        // From here on the item belongs to this session, where an id of the other one
        // would be somebody else's.
        let here = on_this_server();
        let forgotten = tx.execute(
            &format!(
                "UPDATE item AS i
                 SET workspace_id = NULL, pane_id = NULL, tab_id = NULL, agent_name = NULL
                 WHERE id = ?1 AND NOT ({here})"
            ),
            params![item.id, this_server()],
        )?;
        tx.execute(
            "UPDATE item
             SET workspace_id = COALESCE(?1, workspace_id),
                 pane_id = COALESCE(?2, pane_id),
                 tab_id = COALESCE(?3, tab_id),
                 agent_name = COALESCE(?4, agent_name),
                 updated_at = ?5
             WHERE id = ?6",
            params![workspace_id, pane_id, tab_id, agent_name, now, item.id],
        )?;
        // A workspace or a tab says nothing new about the agent. Of what kind another one is,
        // Herdr knows.
        let is_same = |given: Option<&str>, known: &Option<String>| {
            given.is_none_or(|given| known.as_deref() == Some(given))
        };
        let keeps_agent = forgotten == 0
            && is_same(pane_id, &item.pane_id)
            && is_same(agent_name, &item.agent_name);
        let session: Option<String> = match agent_session {
            Some(session) => Some(session.to_string()),
            None if keeps_agent => tx.query_row(
                &format!("SELECT {LINK_SESSION} FROM item i WHERE i.id = ?1"),
                [item.id],
                |row| row.get(0),
            )?,
            None => None,
        };
        let kind: Option<String> = match keeps_agent {
            true => tx.query_row(
                &format!("SELECT {LINK_KIND} FROM item i WHERE i.id = ?1"),
                [item.id],
                |row| row.get(0),
            )?,
            false => None,
        };
        if !keeps_agent {
            // Of the other one, nobody has seen that it waits.
            developer_waits(&tx, &item, false, AGENT_GONE, None)?;
        }
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, note, payload_json)
             VALUES (?1, ?2, 'linked', 'workspace/pane/agent link updated', ?3)",
            params![
                item.id,
                now,
                EventPayload::AgentLink(AgentLinkPayload {
                    herdr_socket: this_server(),
                    agent_kind: kind,
                    agent_session: session,
                })
                .to_json_for(EventKind::Linked)
            ],
        )?;

        tx.commit()?;
        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }

    pub fn unlink_item(&mut self, board_id: i64, key: &str) -> Result<Item, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        let now = now_rfc3339();

        developer_waits(&tx, &item, false, AGENT_GONE, None)?;
        tx.execute(
            "UPDATE item
             SET workspace_id = NULL, pane_id = NULL, tab_id = NULL, agent_name = NULL,
                 blocked_by = CASE WHEN blocked_by = 'agent' THEN NULL ELSE blocked_by END,
                 awaiting_agent_work = 0, updated_at = ?1
             WHERE id = ?2",
            params![now, item.id],
        )?;
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, note)
             VALUES (?1, ?2, 'unlinked', 'workspace/pane/agent link cleared')",
            params![item.id, now],
        )?;

        tx.commit()?;
        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }

    /// Declare a block. `caller_pane` is the Herdr pane the request comes from:
    /// the human has to be notified if it was the item's own agent.
    pub fn block_item(
        &mut self,
        board_id: i64,
        key: &str,
        reason: Option<&str>,
        caller_pane: Option<&str>,
    ) -> Result<Item, StoreError> {
        let tx = self.write_tx()?;
        let mut item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        // The reason starts a block of its own.
        end_approval_wait(&tx, &mut item)?;
        ensure_transition(item.status, Status::Blocked)?;
        let event_id = apply_transition(
            &tx,
            &item,
            Status::Blocked,
            Some(BlockedBy::Human),
            EventKind::Blocked,
            reason,
        )?;
        if !is_own_agent(&item, caller_pane) {
            mark_own(&tx, event_id)?;
        }
        tx.commit()?;
        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }

    /// End a declared block. `caller_pane` is the Herdr pane the request comes
    /// from.
    ///
    /// An agent that unblocks its own item is already at work. For anyone else
    /// the agent has yet to continue, so until it does, its old idle/done must
    /// not send the item to Review.
    pub fn unblock_item(
        &mut self,
        board_id: i64,
        key: &str,
        note: Option<&str>,
        caller_pane: Option<&str>,
    ) -> Result<Item, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        if let Some(wait) = item.agent_wait() {
            let (key, role) = (item.key.clone(), wait.role);
            return Err(StoreError::AgentWaits { key, role });
        }
        if item.status != Status::Blocked {
            return Err(StoreError::ItemNotBlocked(item.status));
        }
        ensure_transition(item.status, Status::InProgress)?;
        apply_transition(
            &tx,
            &item,
            Status::InProgress,
            None,
            EventKind::Unblocked,
            note,
        )?;
        if !is_own_agent(&item, caller_pane) {
            await_linked_agent(&tx, &item)?;
        }
        tx.commit()?;
        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }

    /// Have the items of a board follow their agents, which Herdr lists like this now.
    ///
    /// An agent that waits for the checks of its item or for an `item test` counts as at work for as
    /// long as these are running, so the caller has to end those before whose process is gone.
    #[cfg(test)]
    pub fn apply_agent_states(
        &mut self,
        board_id: i64,
        updates: &[AgentStateUpdate],
    ) -> Result<Vec<AgentSyncChange>, StoreError> {
        self.apply_agent_states_at(
            board_id,
            updates,
            Timestamp::now(),
            crate::domain::DEFAULT_TEST_LIMIT,
        )
    }

    /// The same, with what the agents mean judged as of `now`, and `limit` how long a test of an
    /// agent counts. The event hook passes the same moment to [`Self::agent_settles_in`], so that a
    /// stop it has to wait for is not missed.
    pub fn apply_agent_states_at(
        &mut self,
        board_id: i64,
        updates: &[AgentStateUpdate],
        now: Timestamp,
        limit: SignedDuration,
    ) -> Result<Vec<AgentSyncChange>, StoreError> {
        self.apply_agent_states_where(board_id, Agents::Here(updates), |_| true, now, limit)
    }

    /// The same for the items whose agents were in the Herdr session `socket`, which is
    /// gone: what a sync over there would have done once they had exited.
    pub fn apply_gone_session(
        &mut self,
        board_id: i64,
        socket: &str,
        limit: SignedDuration,
    ) -> Result<Vec<AgentSyncChange>, StoreError> {
        self.apply_agent_states_where(
            board_id,
            Agents::Gone(socket),
            |_| true,
            Timestamp::now(),
            limit,
        )
    }

    /// Like `apply_agent_states`, but only for those of the items `keys` that
    /// wait for their agent to start working.
    pub fn apply_agent_states_to_waiting(
        &mut self,
        board_id: i64,
        keys: &[&str],
        updates: &[AgentStateUpdate],
        limit: SignedDuration,
    ) -> Result<Vec<AgentSyncChange>, StoreError> {
        self.apply_agent_states_where(
            board_id,
            Agents::Here(updates),
            |item| item.awaiting_agent_work && keys.contains(&item.key.as_str()),
            Timestamp::now(),
            limit,
        )
    }

    fn apply_agent_states_where(
        &mut self,
        board_id: i64,
        agents: Agents<'_>,
        included: impl Fn(&Item) -> bool,
        now: Timestamp,
        limit: SignedDuration,
    ) -> Result<Vec<AgentSyncChange>, StoreError> {
        let tx = self.write_tx()?;
        let checks = developer_tests(&tx, board_id, now, limit)?;
        let mut changes = Vec::new();
        for item in linked_items(&tx, board_id, agents)? {
            if !included(&item) {
                continue;
            }
            let agent = find_agent_update(&item, agents.listed()).map(|update| &update.status);
            let checks = checks.get(&item.id).copied().unwrap_or_default();
            let decision = agent_sync_transition(&item, agent, checks, now);
            let agent_status = agent.map_or(AGENT_GONE, AgentStatus::as_str);
            changes.extend(follow_agent(&tx, &item, agent_status, decision, None)?);
        }

        tx.commit()?;
        Ok(changes)
    }

    /// Id of the newest event on any board, 0 if there is none.
    pub fn last_event_id(&self) -> Result<i64, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT COALESCE(MAX(id), 0) FROM item_event", [], |row| {
                row.get(0)
            })?)
    }

    /// What agents have changed on all boards since the event
    /// `event_id`, no matter which process called it.
    pub fn agent_changes_after(&self, event_id: i64) -> Result<Vec<AgentSyncChange>, StoreError> {
        // Only `follow_agent` and `record_wait` write the payload. `block_item` records an
        // `agent_sync` event too, but as part of a change of its own.
        let mut stmt = self.conn.prepare(
            "SELECT i.board_id, e.id, i.key,
                    COALESCE(e.from_status, json_extract(e.payload_json, '$.from')) AS was,
                    COALESCE(e.to_status, json_extract(e.payload_json, '$.to')) AS is_now,
                    json_extract(e.payload_json, '$.agent_status'),
                    json_extract(e.payload_json, '$.machine'),
                    json_extract(e.payload_json, '$.role')
             FROM item_event e JOIN item i ON i.id = e.item_id
             WHERE e.id > ?1 AND e.kind IN ('agent_sync', 'agent_waiting', 'agent_wait_over')
               AND e.payload_json IS NOT NULL AND was <> is_now
             ORDER BY e.id",
        )?;
        let rows = stmt.query_map([event_id], |row| {
            Ok(AgentSyncChange {
                board_id: row.get(0)?,
                event_id: row.get(1)?,
                key: row.get(2)?,
                from: status_column(row, 3)?,
                to: status_column(row, 4)?,
                agent_status: row.get(5)?,
                machine: row.get(6)?,
                waiting: row
                    .get::<_, Option<String>>(7)?
                    .and_then(|role| AgentRole::parse(&role)),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// The boards that an agent of this Herdr session works for, as the Developer
    /// Agent of an item, in a pending review or finalize round, as the Reviewer whose
    /// verdict Automatic Review has to act on, or as a Finalizer whose result lets the
    /// next item be merged.
    ///
    /// An agent of another session can have the same pane id. A link made by an
    /// older version may not say which session it is about, and then belongs to any.
    pub fn boards_of_agent(
        &self,
        pane_id: &str,
        agent_name: Option<&str>,
    ) -> Result<Vec<Board>, StoreError> {
        let here = on_this_server();
        let round_here = round_on_this_server("r.herdr_socket");
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {BOARD_COLUMNS} FROM board WHERE id IN (
               SELECT i.board_id FROM item i
               WHERE i.archived_at IS NULL AND (i.pane_id = ?1 OR i.agent_name = ?3)
                 AND {here}
               UNION
               SELECT i.board_id FROM item_review r JOIN item i ON i.id = r.item_id
               WHERE (r.reviewer_pane = ?1 OR r.reviewer_agent = ?3)
                 AND (r.state = 'pending'
                      OR EXISTS (SELECT 1 FROM auto_review a
                                 WHERE a.review_id = r.id AND a.superseded_at IS NULL
                                   AND a.step <> 'approved'))
                 AND {round_here}
               UNION
               SELECT i.board_id FROM item_finalize r JOIN item i ON i.id = r.item_id
               WHERE (r.pane_id = ?1 OR r.agent = ?3)
                 AND (r.state = 'pending'
                      OR EXISTS (SELECT 1 FROM item_finalize f JOIN item q ON q.id = f.item_id
                                 WHERE f.state = 'queued' AND q.board_id = i.board_id)
                      OR EXISTS (SELECT 1 FROM queued_start s JOIN item q ON q.id = s.item_id
                                 WHERE s.state = 'queued' AND q.board_id = i.board_id))
                 AND {round_here}
             )
             ORDER BY id"
        ))?;
        let rows = stmt.query_map(params![pane_id, this_server(), agent_name], map_board)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// The items of a board whose agents have ended their turn to wait for the checks, each with
    /// the round that is under way according to the database: it runs or waits for its turn.
    /// `updates` are the agents as Herdr lists them now.
    pub fn agents_waiting_for_checks(
        &self,
        board_id: i64,
        updates: &[AgentStateUpdate],
    ) -> Result<Vec<(i64, CheckRound)>, StoreError> {
        let mut rounds = self.current_checks(board_id)?;
        rounds.retain(|_, round| round.is_under_way());
        if rounds.is_empty() {
            return Ok(Vec::new());
        }
        let items = linked_items(&self.conn, board_id, Agents::Here(updates))?.into_iter();
        let waiting = items.filter_map(|item| {
            let round = rounds.remove(&item.id)?;
            let agent = find_agent_update(&item, updates).map(|update| &update.status);
            waits_for_checks(&item, agent, ItemChecks::Running).then_some((item.id, round))
        });
        Ok(waiting.collect())
    }

    /// The same for what the agents run with `item test`: the items, each with a test that goes on
    /// according to the database. An item whose agent runs several is there several times.
    /// `limit` is how long a test counts.
    pub fn agents_waiting_for_tests(
        &self,
        board_id: i64,
        updates: &[AgentStateUpdate],
        limit: SignedDuration,
    ) -> Result<Vec<(i64, i64)>, StoreError> {
        waiting_for_tests(&self.conn, board_id, updates, limit)
    }

    /// How long until `apply_agent_states_at` accepts that the agent in `pane_id`
    /// has stopped, if it has (see [`agent_stop_wait`]). It is worked out as of `now`, the
    /// same moment at which the agents were judged. A stop that is due already is looked at
    /// again at once, not never, should the sync have judged it a moment before.
    pub fn agent_settles_in(
        &self,
        board_id: i64,
        pane_id: &str,
        updates: &[AgentStateUpdate],
        now: Timestamp,
        limit: SignedDuration,
    ) -> Result<Option<SettlesIn>, StoreError> {
        let checks = developer_tests(&self.conn, board_id, now, limit)?;
        let pane_id = Some(pane_id);
        let mut longest: Option<SettlesIn> = None;
        for item in linked_items(&self.conn, board_id, Agents::Here(updates))? {
            let agent = find_agent_update(&item, updates);
            let in_pane = item.pane_id.as_deref() == pane_id
                || agent.is_some_and(|agent| agent.pane_id.as_deref() == pane_id);
            if !in_pane {
                continue;
            }
            let checks = checks.get(&item.id).copied().unwrap_or_default();
            let agent = agent.map(|agent| &agent.status);
            let wait = agent_stop_wait(&item, agent, checks, now);
            let wait = match wait {
                Some(wait) => Some(wait),
                None => {
                    let due = agent_sync_transition(&item, agent, checks, now)
                        .transition
                        .is_some();
                    due.then(|| SettlesIn {
                        settle: Some(SignedDuration::ZERO),
                        ..SettlesIn::default()
                    })
                }
            };
            if let Some(wait) = wait {
                longest = Some(longest.map_or(wait, |it| it.joined(wait)));
            }
        }
        Ok(longest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::{AgentStatus, BlockedBy, CheckState, ReviewVerdict, ReworkBy, Status};
    use crate::store::sqlite::error::StoreError;
    use crate::store::sqlite::test_support::*;
    use crate::store::{EntryVerdicts, FirstStep, NewRework};

    #[test]
    fn unlink_keeps_a_human_block_but_clears_an_agent_block() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("blocked", Some(2)), None)
            .expect("item");
        store.move_item(board.id, &item.key, Status::Ready).unwrap();
        store
            .start_item_link(board.id, &item.key, "w9", "w9:p1", None, "scrum-s-1")
            .unwrap();
        store
            .move_item(board.id, &item.key, Status::Blocked)
            .unwrap();

        // Human-owned block survives an unlink.
        let unlinked = store
            .unlink_item(board.id, &item.key)
            .expect("unlink human");
        assert_eq!(unlinked.status, Status::Blocked);
        assert_eq!(unlinked.blocked_by, Some(BlockedBy::Human));

        // Agent-owned block: return to In Progress (which clears the human
        // block), link a pane, and let sync block it.
        store
            .move_item(board.id, &item.key, Status::InProgress)
            .unwrap();
        store
            .link_item(
                board.id,
                &item.key,
                Some("w9"),
                Some("w9:p1"),
                None,
                Some("scrum-s-1"),
            )
            .unwrap();
        store
            .apply_agent_states(
                board.id,
                &[AgentStateUpdate {
                    pane_id: Some("w9:p1".to_string()),
                    agent_name: Some("scrum-s-1".to_string()),
                    status: AgentStatus::Blocked,
                }],
            )
            .unwrap();

        let blocked = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert_eq!(blocked.status, Status::Blocked);
        assert_eq!(blocked.blocked_by, Some(BlockedBy::Agent));

        let unlinked = store.unlink_item(board.id, &item.key).unwrap();
        assert_eq!(unlinked.blocked_by, None);
    }

    #[test]
    fn an_agent_can_block_an_item_after_its_approval_prompt_did() {
        let mut store = store();
        let board = board(&mut store);
        let key = item_in_review(&mut store, board.id, "needs a key").key;
        store.move_item(board.id, &key, Status::InProgress).unwrap();
        // A sync sees the agent wait for approval to run `item block`.
        store
            .apply_agent_states(
                board.id,
                &[AgentStateUpdate {
                    pane_id: Some("w9:p1".to_string()),
                    agent_name: Some("scrum-s-1".to_string()),
                    status: AgentStatus::Blocked,
                }],
            )
            .unwrap();

        let blocked = store
            .block_item(board.id, &key, Some("which key?"), None)
            .expect("block");
        assert_eq!(blocked.status, Status::Blocked);
        assert_eq!(blocked.blocked_by, Some(BlockedBy::Human));
        let events = store.events_for_item(blocked.id).unwrap();
        let last = events.last().unwrap();
        assert_eq!(last.from_status, Some(Status::InProgress));
        assert_eq!(last.note.as_deref(), Some("which key?"));

        // A declared block is not declared twice.
        assert!(store.block_item(board.id, &key, None, None).is_err());
    }

    #[test]
    fn finds_the_boards_an_agent_works_for() {
        let mut store = store();
        let board = board(&mut store);
        let other = store.get_or_create_board("other", "Other", None).unwrap();
        // The Developer Agent `scrum-s-1` in w9:p1.
        let key = item_in_review(&mut store, board.id, "linked").key;
        let slugs = |store: &Store, pane: &str, name: Option<&str>| {
            let boards = store.boards_of_agent(pane, name).unwrap();
            boards.into_iter().map(|b| b.slug).collect::<Vec<_>>()
        };
        assert_eq!(slugs(&store, "w9:p1", None), ["demo"]);
        assert_eq!(slugs(&store, "w1:p1", Some("scrum-s-1")), ["demo"]);
        assert!(slugs(&store, "w1:p1", Some("someone")).is_empty());
        assert!(slugs(&store, "w1:p1", None).is_empty());

        // A Reviewer or Finalizer counts until its round is over.
        start_test_review(&mut store, board.id, &key);
        assert_eq!(slugs(&store, "w10:p1", None), ["demo"]);
        assert_eq!(slugs(&store, "w1:p1", Some("review-s-1")), ["demo"]);
        store.move_item(board.id, &key, Status::InProgress).unwrap();
        assert!(slugs(&store, "w10:p1", Some("review-s-1")).is_empty());
        store.move_item(board.id, &key, Status::Review).unwrap();

        // The verdict of this one still has to be acted on.
        let item = store.get_item(board.id, &key).unwrap().unwrap();
        let auto = store
            .start_auto_review(item.id, None, FirstStep::Asking)
            .unwrap();
        start_test_review_for(&mut store, board.id, &key, Some(auto.id));
        let token = "secret-token";
        store
            .finish_review(
                board.id,
                &key,
                ReviewVerdict::Rejected,
                None,
                token,
                false,
                EntryVerdicts::default(),
            )
            .unwrap();
        assert_eq!(slugs(&store, "w10:p1", None), ["demo"]);
        store.end_auto_review(auto.id).unwrap();
        assert!(slugs(&store, "w10:p1", None).is_empty());

        start_test_finalize(&mut store, board.id, &key);
        assert_eq!(slugs(&store, "w20:p1", None), ["demo"]);
        assert_eq!(slugs(&store, "w1:p1", Some("finalize-s-1")), ["demo"]);

        // One agent can be linked on several boards.
        let elsewhere = store
            .create_item(other.id, &new_item("elsewhere", None), None)
            .unwrap();
        store
            .link_item(other.id, &elsewhere.key, None, Some("w9:p1"), None, None)
            .unwrap();
        assert_eq!(slugs(&store, "w9:p1", None), ["demo", "other"]);
    }

    /// An agent of another session can have the same pane id and name.
    #[test]
    fn an_agent_works_for_the_boards_with_a_round_in_its_session() {
        for (link, round, is_here) in whereabouts() {
            let mut store = store();
            let board = board(&mut store);
            let reviewed = item_in_review(&mut store, board.id, "one");
            start_test_review(&mut store, board.id, &reviewed.key);
            let merged = item_in_review(&mut store, board.id, "two");
            start_test_finalize(&mut store, board.id, &merged.key);
            for item in [&reviewed, &merged] {
                link_in_session(&store, item.id, link.as_deref());
                rounds_in_session(&store, item.id, round.as_deref());
            }
            for (pane, name) in [
                ("w10:p1", None),
                ("w1:p1", Some("review-s-1")),
                ("w20:p1", None),
                ("w1:p1", Some("finalize-s-1")),
            ] {
                let boards = store.boards_of_agent(pane, name).unwrap();
                assert_eq!(!boards.is_empty(), is_here, "{pane} {link:?} {round:?}");
            }
            let boards = store.boards_of_agent("w9:p1", None).unwrap();
            assert_eq!(!boards.is_empty(), link.as_deref() != ELSEWHERE);
        }
    }

    #[test]
    fn every_way_to_link_an_item_records_the_session() {
        let mut store = store();
        let board = board(&mut store);
        let recorded = |store: &Store, item: &Item| -> Option<String> {
            store
                .conn
                .query_row(
                    &format!("SELECT {LINK_SERVER} FROM item i WHERE i.id = ?1"),
                    [item.id],
                    |row| row.get(0),
                )
                .unwrap()
        };
        let plain = new_item("plain", None);
        let unlinked = store.create_item(board.id, &plain, None).unwrap();
        assert_eq!(recorded(&store, &unlinked), None);

        let mut linked = new_item("linked", None);
        linked.pane_id = Some("w9:p1".to_string());
        let created = store.create_item(board.id, &linked, None).unwrap();
        let started = item_in_review(&mut store, board.id, "started");
        store
            .link_item(board.id, &unlinked.key, None, Some("w9:p1"), None, None)
            .unwrap();
        for item in [&created, &started, &unlinked] {
            assert_eq!(recorded(&store, item), Some(this_server()), "{}", item.key);
        }
    }

    #[test]
    fn the_kind_of_an_agent_is_that_of_the_last_one_that_was_started_or_linked() {
        let mut store = store();
        let board = board(&mut store);
        let key = ready_item(&mut store, board.id);
        let agent = |pane_id, agent_name, kind| NewAgentLink {
            workspace_id: "w9",
            tab_id: None,
            pane_id,
            agent_name,
            kind,
            agent_session: None,
        };
        let rework = NewRework {
            by: ReworkBy::Human,
            reason: "no tests",
            commit: None,
            unmerged_base: None,
            kind: None,
            agent_kind: None,
        };
        let recorded = |store: &Store| {
            let agents = store.recorded_agents(board.id).expect("agents");
            let agents = agents.into_iter().map(|agent| (agent.kind, agent.pane_id));
            agents.collect::<Vec<_>>()
        };
        let is =
            |kind: Option<&str>, pane: &str| vec![(kind.map(String::from), Some(pane.to_string()))];
        assert_eq!(recorded(&store), []);

        let started = store.start_item(board.id, &key, agent("w9:p1", "dev", "codex"));
        let id = started.expect("start").id;
        assert_eq!(recorded(&store), is(Some("codex"), "w9:p1"));
        for (new_agent, expected) in [
            (None, is(Some("codex"), "w9:p1")),
            (Some(agent("w9:p2", "dev-2", "pi")), is(Some("pi"), "w9:p2")),
        ] {
            let review = store.move_item(board.id, &key, Status::Review);
            review.expect("review");
            let returned = store.rework_item(board.id, &key, rework, new_agent);
            returned.expect("rework");
            assert_eq!(recorded(&store), expected);
        }

        // It is still the same agent.
        let link = |store: &mut Store, workspace, pane, name| {
            let linked = store.link_item(board.id, &key, workspace, pane, None, name);
            linked.expect("link");
            recorded(store)
        };
        let same = link(&mut store, Some("w10"), Some("w9:p2"), None);
        assert_eq!(same, is(Some("pi"), "w9:p2"));
        // Herdr knows more about any other one than what was here before.
        let other = link(&mut store, None, Some("w9:p3"), None);
        assert_eq!(other, is(None, "w9:p3"));

        // It is in the pane with the same id somewhere else.
        link_in_session(&store, id, ELSEWHERE);
        assert_eq!(recorded(&store), [(None, None)]);
        store.unlink_item(board.id, &key).expect("unlink");
        assert_eq!(recorded(&store), []);
    }

    /// What is on record is what tells the agent from another one that takes its pane or name.
    #[test]
    fn the_session_of_the_linked_agent_stays_on_record() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "work");
        let pane = item.pane_id.clone().expect("a pane");
        assert_eq!(store.linked_agent_session(item.id).unwrap(), None);

        let told = [(pane.clone(), "first".to_string())];
        store
            .record_linked_agent_sessions(&this_server(), &told)
            .expect("record");
        assert_eq!(
            store.linked_agent_session(item.id).unwrap().as_deref(),
            Some("first")
        );
        let told = [(pane, "second".to_string())];
        store
            .record_linked_agent_sessions(&this_server(), &told)
            .expect("record again");
        assert_eq!(
            store.linked_agent_session(item.id).unwrap().as_deref(),
            Some("first")
        );

        let linked = store.link_item_with_session(
            board.id,
            &item.key,
            None,
            Some("w9:p1"),
            None,
            Some("dev"),
            Some("second"),
        );
        let linked = linked.expect("link");
        assert_eq!(
            store.linked_agent_session(linked.id).unwrap().as_deref(),
            Some("second")
        );
    }

    #[test]
    fn work_in_review_stays_that_of_its_agent_without_a_link_until_the_run_ends() {
        use Status::{Done, InProgress, Ready, Review};
        let claude = Some((Some("claude".to_string()), None));
        for end in [Done, Ready] {
            let mut store = store();
            let board = board(&mut store);
            let item = item_in_review(&mut store, board.id, "work");
            let recorded = |store: &Store| {
                let agents = store.recorded_agents(board.id).expect("agents");
                let mut agents = agents.into_iter().map(|agent| (agent.kind, agent.pane_id));
                agents.next()
            };
            store.unlink_item(board.id, &item.key).expect("unlink");
            // It is nobody to ask, or to send anything to.
            assert_eq!(recorded(&store), claude);

            let mut move_to = |status| {
                let moved = store.move_item(board.id, &item.key, status);
                moved.expect("move");
                recorded(&store)
            };
            assert_eq!(move_to(InProgress), None, "nobody works on it");
            assert_eq!(move_to(Review), claude);
            if end == Ready {
                move_to(InProgress);
            }
            // What comes to Review after that is somebody else's work.
            for status in [end, InProgress, Review] {
                assert_eq!(move_to(status), None, "{end}, then {status}");
            }
        }
    }

    #[test]
    fn a_reviewer_is_on_record_for_as_long_as_it_is_at_work() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "work");
        let recorded = |store: &Store| {
            let reviewers = store.recorded_reviewers(board.id).expect("reviewers");
            let reviewers = reviewers.into_iter().map(|it| (it.kind, it.pane_id));
            reviewers.collect::<Vec<_>>()
        };
        assert_eq!(recorded(&store), []);
        let review = start_test_review(&mut store, board.id, &item.key);
        let (kind, pane) = (Some("claude".to_string()), Some("w10:p1".to_string()));
        assert_eq!(recorded(&store), [(kind.clone(), pane.clone())]);
        rounds_in_session(&store, item.id, ELSEWHERE);
        assert_eq!(recorded(&store), [(kind, None)]);

        // As an older version has left it.
        rounds_in_session(&store, item.id, None);
        let forget = "UPDATE item_event SET payload_json = NULL WHERE kind = 'review_requested'";
        store.conn.execute(forget, []).expect("forget");
        assert_eq!(recorded(&store), [(None, pane)]);
        store.abandon_review(review.id, "enough").expect("cancel");
        assert_eq!(recorded(&store), []);
    }

    #[test]
    fn says_in_which_other_session_an_item_and_its_rounds_are() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "work");
        let review = start_test_review(&mut store, board.id, &item.key);
        for (link, round, _) in whereabouts() {
            link_in_session(&store, item.id, link.as_deref());
            rounds_in_session(&store, item.id, round.as_deref());
            let other = |socket: Option<String>| socket.filter(|it| *it != this_server());
            let expected = other(link.clone());
            assert_eq!(store.other_session_of_item(item.id).unwrap(), expected);
            assert_eq!(
                store.is_in_this_session(item.id).unwrap(),
                expected.is_none()
            );
            let panes = store.panes_in_this_session(board.id).unwrap();
            let pane = expected.is_none().then(|| "w9:p1".to_string());
            assert_eq!(panes.get(&item.id), pane.as_ref(), "{link:?}");
            assert_eq!(
                store.other_session_of_review(review.id).unwrap(),
                other(round.clone().or(link.clone())),
                "{link:?} {round:?}"
            );
        }
    }

    #[test]
    fn lists_the_panes_of_one_board_in_this_session() {
        let mut store = store();
        let board = board(&mut store);
        let other_board = store.get_or_create_board("other", "Other", None);
        let other_board = other_board.expect("board");
        // All of them have the same pane id.
        let here = item_in_review(&mut store, board.id, "here");
        let elsewhere = item_in_review(&mut store, board.id, "elsewhere");
        link_in_session(&store, elsewhere.id, ELSEWHERE);
        item_in_review(&mut store, other_board.id, "on another board");
        ready_item(&mut store, board.id);

        let panes = store.panes_in_this_session(board.id).unwrap();
        assert_eq!(panes, HashMap::from([(here.id, "w9:p1".to_string())]));
    }

    #[test]
    fn a_link_keeps_only_the_ids_of_its_own_session() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "work");
        let link = |store: &mut Store, pane| {
            let linked = store.link_item(board.id, &item.key, None, Some(pane), None, None);
            let linked = linked.expect("link");
            (linked.workspace_id, linked.pane_id, linked.agent_name)
        };
        let here = (Some("w9".into()), Some("w9:p2".into()), item.agent_name);
        assert_eq!(link(&mut store, "w9:p2"), here);
        link_in_session(&store, item.id, ELSEWHERE);
        assert_eq!(
            link(&mut store, "w9:p3"),
            (None, Some("w9:p3".into()), None)
        );
    }

    #[test]
    fn lists_what_agent_states_changed_since_an_event() {
        let mut store = store();
        let board = board(&mut store);
        assert_eq!(store.last_event_id().unwrap(), 0);
        let key = item_in_review(&mut store, board.id, "watched").key;
        store.move_item(board.id, &key, Status::InProgress).unwrap();
        let start = store.last_event_id().unwrap();

        let update = |status| AgentStateUpdate {
            pane_id: Some("w9:p1".to_string()),
            agent_name: None,
            status,
        };
        let first = store
            .apply_agent_states(board.id, &[update(AgentStatus::Blocked)])
            .unwrap();
        // Ends the agent's block as a part of declaring its own.
        store
            .block_item(board.id, &key, Some("which key?"), None)
            .unwrap();
        store
            .unblock_item(board.id, &key, None, Some("w9:p1"))
            .unwrap();
        let second = store
            .apply_agent_states(board.id, &[update(AgentStatus::Done)])
            .unwrap();
        assert_eq!((first.len(), second.len()), (1, 1));

        assert_eq!(
            store.agent_changes_after(start).unwrap(),
            [first.clone(), second.clone()].concat()
        );
        assert_eq!(
            store.agent_changes_after(first[0].event_id).unwrap(),
            second
        );
        let newest = store.last_event_id().unwrap();
        assert!(store.agent_changes_after(newest).unwrap().is_empty());
    }

    #[test]
    fn start_link_and_agent_sync() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("agent task", Some(3)), None)
            .expect("item");
        store
            .move_item(board.id, &item.key, Status::Ready)
            .expect("ready");

        let item = store
            .start_item_link(board.id, &item.key, "w9", "w9:p1", None, "scrum-s-1")
            .expect("start link");
        assert_eq!(item.status, Status::InProgress);
        assert_eq!(item.workspace_id.as_deref(), Some("w9"));
        assert_eq!(item.pane_id.as_deref(), Some("w9:p1"));
        assert_eq!(item.agent_name.as_deref(), Some("scrum-s-1"));

        let update = |status: &str| AgentStateUpdate {
            pane_id: Some("w9:p1".to_string()),
            agent_name: Some("scrum-s-1".to_string()),
            status: AgentStatus::parse(status),
        };

        let changes = store
            .apply_agent_states(board.id, &[update("blocked")])
            .expect("blocked sync");
        assert_eq!(changes.len(), 1);
        let item = store
            .get_item(board.id, &item.key)
            .expect("get")
            .expect("exists");
        assert_eq!(item.status, Status::Blocked);
        assert_eq!(item.blocked_by, Some(BlockedBy::Agent));

        store
            .apply_agent_states(board.id, &[update("working")])
            .expect("working sync");
        let item = store
            .get_item(board.id, &item.key)
            .expect("get")
            .expect("exists");
        assert_eq!(item.status, Status::InProgress);
        assert_eq!(item.blocked_by, None);

        store
            .apply_agent_states(board.id, &[update("done")])
            .expect("done sync");
        let item = store
            .get_item(board.id, &item.key)
            .expect("get")
            .expect("exists");
        assert_eq!(item.status, Status::Review);
        assert_eq!(item.blocked_by, None);

        let unlinked = store.unlink_item(board.id, &item.key).expect("unlink");
        assert_eq!(unlinked.workspace_id, None);
        assert_eq!(unlinked.pane_id, None);
        assert_eq!(unlinked.agent_name, None);
    }

    #[test]
    fn moving_back_to_ready_clears_the_agent_link() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("restart me", Some(3)), None)
            .expect("item");
        store
            .move_item(board.id, &item.key, Status::Ready)
            .expect("ready");
        store
            .start_item_link(board.id, &item.key, "w9", "w9:p1", None, "scrum-s-1")
            .expect("start link");

        let ready = store
            .move_item(board.id, &item.key, Status::Ready)
            .expect("back to ready");
        assert_eq!(ready.status, Status::Ready);
        assert_eq!(ready.workspace_id, None);
        assert_eq!(ready.pane_id, None);
        assert_eq!(ready.agent_name, None);

        // A done item reopened for more work also starts a new run.
        store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("in progress");
        store
            .link_item(
                board.id,
                &item.key,
                Some("w9"),
                Some("w9:p1"),
                None,
                Some("scrum-s-1"),
            )
            .expect("link");
        store
            .move_item(board.id, &item.key, Status::Review)
            .expect("review");
        store
            .move_item(board.id, &item.key, Status::Done)
            .expect("done");
        let reopened = store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("reopen");
        assert_eq!(reopened.status, Status::InProgress);
        assert_eq!(reopened.workspace_id, None);
        assert_eq!(reopened.pane_id, None);
        assert_eq!(reopened.agent_name, None);
    }

    /// The hook judges the agent and works out how long to wait from the same moment, and a
    /// grace that ends in between is looked at again at once.
    #[test]
    fn a_grace_that_ends_between_the_judgment_and_the_wait_is_looked_at_again_at_once() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("idle task", Some(3)), None)
            .expect("item");
        store
            .move_item(board.id, &item.key, Status::Ready)
            .expect("ready");
        let started = store
            .start_item_link(board.id, &item.key, "w9", "w9:p1", None, "scrum-s-1")
            .expect("start link");
        let update = AgentStateUpdate {
            pane_id: Some("w9:p1".to_string()),
            agent_name: Some("scrum-s-1".to_string()),
            status: AgentStatus::Idle,
        };
        let updated: Timestamp = started.updated_at.parse().expect("updated at");
        let deadline = updated + crate::domain::review_settle_grace();
        let before = deadline - SignedDuration::from_secs(1);
        let after = deadline + SignedDuration::from_secs(1);

        // The decision still sees the grace: the agent has not stopped.
        let changes = store
            .apply_agent_states_at(
                board.id,
                std::slice::from_ref(&update),
                before,
                crate::domain::DEFAULT_TEST_LIMIT,
            )
            .expect("fresh idle sync");
        assert!(changes.is_empty());

        // The grace ends before the wait is worked out: look again at once, not never.
        let wait = store
            .agent_settles_in(
                board.id,
                "w9:p1",
                std::slice::from_ref(&update),
                after,
                crate::domain::DEFAULT_TEST_LIMIT,
            )
            .expect("settle time");
        assert_eq!(
            wait.and_then(|wait| wait.wait()),
            Some(SignedDuration::ZERO)
        );

        // That next look moves the item, and afterwards there is nothing to wait for.
        let changes = store
            .apply_agent_states_at(
                board.id,
                std::slice::from_ref(&update),
                after,
                crate::domain::DEFAULT_TEST_LIMIT,
            )
            .expect("settled idle sync");
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].to, Status::Review);
        let wait = store
            .agent_settles_in(
                board.id,
                "w9:p1",
                std::slice::from_ref(&update),
                after,
                crate::domain::DEFAULT_TEST_LIMIT,
            )
            .expect("settle time");
        assert_eq!(wait, None);
    }

    #[test]
    fn idle_agent_finishes_after_the_settle_grace() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("idle task", Some(3)), None)
            .expect("item");
        store
            .move_item(board.id, &item.key, Status::Ready)
            .expect("ready");
        store
            .start_item_link(board.id, &item.key, "w9", "w9:p1", None, "scrum-s-1")
            .expect("start link");

        let update = AgentStateUpdate {
            pane_id: Some("w9:p1".to_string()),
            agent_name: Some("scrum-s-1".to_string()),
            status: AgentStatus::Idle,
        };

        // Right after start the agent is idle before it picks up the prompt.
        let changes = store
            .apply_agent_states(board.id, std::slice::from_ref(&update))
            .expect("fresh idle sync");
        assert!(changes.is_empty());
        let item = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert_eq!(item.status, Status::InProgress);

        store
            .backdate_item(board.id, &item.key, "2020-01-01T00:00:00Z")
            .expect("backdate");
        let changes = store
            .apply_agent_states(board.id, std::slice::from_ref(&update))
            .expect("settled idle sync");
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].to, Status::Review);
        let item = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert_eq!(item.status, Status::Review);
        assert_eq!(item.blocked_by, None);
    }

    /// S-1 is at work and has asked for its checks, which run.
    fn checking() -> (Store, Board, Item, CheckRound) {
        let mut store = store();
        let board = board(&mut store);
        let key = ready_item(&mut store, board.id);
        let started = store.start_item_link(board.id, &key, "w9", "w9:p1", None, "scrum-s-1");
        let item = started.expect("start link");
        store
            .backdate_item(board.id, &key, "2020-01-01T00:00:00Z")
            .expect("backdate");
        let round = store.request_check_by_hand(board.id, &key, Some("w9:p1"));
        let round = round.expect("request");
        assert!(store.begin_check(round.id).expect("begin"));
        (store, board, item, round)
    }

    fn sees(store: &mut Store, board: &Board, status: &str) -> Vec<(Status, String)> {
        let update = AgentStateUpdate {
            pane_id: Some("w9:p1".to_string()),
            agent_name: Some("scrum-s-1".to_string()),
            status: AgentStatus::parse(status),
        };
        let changes = store.apply_agent_states(board.id, &[update]);
        let changes = changes.expect("sync").into_iter();
        changes
            .map(|change| (change.to, change.agent_status))
            .collect()
    }

    #[test]
    fn an_agent_that_waits_for_its_checks_leaves_the_item_in_progress() {
        for status in ["idle", "done"] {
            let (mut store, board, item, round) = checking();
            assert_eq!(sees(&mut store, &board, status), []);
            assert!(store.finish_check(&round, &[], 0).expect("finish"));
            assert_eq!(sees(&mut store, &board, status), []);

            let update = "UPDATE item_check SET finished_at = '2020-01-01T00:00:00Z'";
            store.conn.execute(update, []).expect("age");
            let to_review = (Status::Review, status.to_string());
            assert_eq!(sees(&mut store, &board, status), [to_review]);
            let item = store.get_item(board.id, &item.key).expect("look up");
            assert_eq!(item.expect("S-1").status, Status::Review);
        }
    }

    /// As long as it takes: whether their process still exists is for the sync to find out.
    #[test]
    fn an_agent_whose_checks_wait_for_their_turn_has_not_stopped() {
        let (mut store, board, item, running) = checking();
        store.finish_check(&running, &[], 0).expect("finish");
        let queued = store.request_check_by_hand(board.id, &item.key, Some("w9:p1"));
        let queued = queued.expect("request");
        assert_eq!(queued.state, CheckState::Pending);
        let long_ago = "UPDATE item_check SET opened_at = '2020-01-01T00:00:00Z',
                                              requested_at = '2020-01-01T00:00:00Z'";
        store.conn.execute(long_ago, []).expect("age");
        for status in ["idle", "done"] {
            assert_eq!(sees(&mut store, &board, status), []);
            let update = AgentStateUpdate {
                pane_id: Some("w9:p1".to_string()),
                agent_name: None,
                status: AgentStatus::parse(status),
            };
            let waiting = store.agents_waiting_for_checks(board.id, &[update]);
            let waiting = waiting.expect("read").into_iter();
            let waiting: Vec<_> = waiting.map(|(_, round)| (round.id, round.state)).collect();
            assert_eq!(waiting, [(queued.id, CheckState::Pending)]);
        }

        // A round that nobody has taken on does not excuse anybody.
        let given_back = "UPDATE item_check SET opened_at = NULL WHERE state = 'pending'";
        store.conn.execute(given_back, []).expect("give back");
        assert_eq!(sees(&mut store, &board, "done").len(), 1);
    }

    #[test]
    fn an_agent_that_asks_or_exits_while_its_checks_run_is_noticed_at_once() {
        let (mut store, board, _, _) = checking();
        let blocked = (Status::Blocked, "blocked".to_string());
        assert_eq!(sees(&mut store, &board, "blocked"), [blocked]);
        let goes_on = (Status::InProgress, "idle".to_string());
        assert_eq!(sees(&mut store, &board, "idle"), [goes_on]);

        store
            .backdate_item(board.id, "S-1", "2020-01-01T00:00:00Z")
            .expect("backdate");
        let changes = store.apply_agent_states(board.id, &[]).expect("sync");
        assert_eq!(changes.len(), 1);
        assert_eq!(
            (changes[0].to, &*changes[0].agent_status),
            (Status::Review, AGENT_GONE)
        );
    }

    /// They were about the item as it was reported.
    #[test]
    fn checks_from_before_the_item_came_back_excuse_nobody() {
        let (mut store, board, item, _) = checking();
        for to in [Status::Review, Status::InProgress] {
            store.move_item(board.id, &item.key, to).expect("move");
        }
        assert_eq!(sees(&mut store, &board, "working"), []);
        assert_eq!(sees(&mut store, &board, "done").len(), 1);
    }

    #[test]
    fn only_an_agent_at_rest_is_listed_as_waiting_for_its_checks() {
        let (mut store, board, item, round) = checking();
        let waiting = |store: &Store, status: &str| -> Vec<(i64, i64)> {
            let update = AgentStateUpdate {
                pane_id: Some("w9:p1".to_string()),
                agent_name: None,
                status: AgentStatus::parse(status),
            };
            let waiting = store.agents_waiting_for_checks(board.id, &[update]);
            let waiting = waiting.expect("read").into_iter();
            waiting.map(|(item, round)| (item, round.id)).collect()
        };
        for status in ["idle", "done"] {
            assert_eq!(waiting(&store, status), [(item.id, round.id)]);
        }
        for status in ["working", "blocked", "unknown"] {
            assert_eq!(waiting(&store, status), []);
        }
        store.finish_check(&round, &[], 0).expect("finish");
        assert_eq!(waiting(&store, "idle"), []);
    }

    #[test]
    fn disappeared_agent_returns_item_to_review() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("gone task", Some(3)), None)
            .expect("item");
        store
            .move_item(board.id, &item.key, Status::Ready)
            .expect("ready");
        store
            .start_item_link(board.id, &item.key, "w9", "w9:p1", None, "scrum-s-1")
            .expect("start link");

        // Fresh link: herdr may not list the agent yet, so do nothing.
        let changes = store.apply_agent_states(board.id, &[]).expect("fresh sync");
        assert!(changes.is_empty());

        store
            .backdate_item(board.id, &item.key, "2020-01-01T00:00:00Z")
            .expect("backdate");
        let changes = store.apply_agent_states(board.id, &[]).expect("gone sync");
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].to, Status::Review);
        assert_eq!(changes[0].agent_status, "gone");
        let item = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert_eq!(item.status, Status::Review);
    }

    #[test]
    fn blocks_and_unblocks_items() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("block me", Some(2)), None)
            .expect("item");
        store
            .move_item(board.id, &item.key, Status::Ready)
            .expect("ready");
        store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("in progress");

        let item = store
            .block_item(board.id, &item.key, Some("waiting on API key"), None)
            .expect("block");
        assert_eq!(item.status, Status::Blocked);
        assert_eq!(item.blocked_by, Some(BlockedBy::Human));

        let item = store
            .unblock_item(board.id, &item.key, Some("key arrived"), None)
            .expect("unblock");
        assert_eq!(item.status, Status::InProgress);
        assert_eq!(item.blocked_by, None);

        let ready = store
            .create_item(board.id, &new_item("too early", None), None)
            .expect("ready item");
        store
            .move_item(board.id, &ready.key, Status::Ready)
            .expect("ready");
        assert!(matches!(
            store.block_item(board.id, &ready.key, None, None),
            Err(StoreError::Transition(_))
        ));
        assert!(matches!(
            store.unblock_item(board.id, &ready.key, None, None),
            Err(StoreError::ItemNotBlocked(_))
        ));
    }

    #[test]
    fn human_blocker_survives_agent_sync() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("manual block", Some(2)), None)
            .expect("item");
        store
            .move_item(board.id, &item.key, Status::Ready)
            .expect("ready");
        store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("in progress");
        let item = store
            .move_item(board.id, &item.key, Status::Blocked)
            .expect("blocked");
        assert_eq!(item.blocked_by, Some(BlockedBy::Human));

        store
            .link_item(
                board.id,
                &item.key,
                Some("w1"),
                Some("w1:p1"),
                None,
                Some("reviewer"),
            )
            .expect("link");

        let update = |status: &str| AgentStateUpdate {
            pane_id: Some("w1:p1".to_string()),
            agent_name: Some("reviewer".to_string()),
            status: AgentStatus::parse(status),
        };

        store
            .apply_agent_states(board.id, &[update("working")])
            .expect("working sync");
        let item = store
            .get_item(board.id, &item.key)
            .expect("get")
            .expect("exists");
        assert_eq!(item.status, Status::Blocked);
        assert_eq!(item.blocked_by, Some(BlockedBy::Human));

        store
            .apply_agent_states(board.id, &[update("done")])
            .expect("done sync");
        let item = store
            .get_item(board.id, &item.key)
            .expect("get")
            .expect("exists");
        assert_eq!(item.status, Status::Blocked);
        assert_eq!(item.blocked_by, Some(BlockedBy::Human));
    }

    #[test]
    fn rework_move_survives_a_finished_agent() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("rework me", Some(3)), None)
            .expect("item");
        store
            .move_item(board.id, &item.key, Status::Ready)
            .expect("ready");
        store
            .start_item_link(
                board.id,
                &item.key,
                "w9",
                "w9:p1",
                Some("w9:t1"),
                "scrum-s-1",
            )
            .expect("start");

        let update = |status: &str| AgentStateUpdate {
            pane_id: Some("w9:p1".to_string()),
            agent_name: Some("scrum-s-1".to_string()),
            status: AgentStatus::parse(status),
        };

        // The agent finishes: Review.
        store
            .apply_agent_states(board.id, &[update("done")])
            .expect("done");
        let item = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert_eq!(item.status, Status::Review);

        // The human asks for changes.
        store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("rework");
        let item = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert!(item.awaiting_agent_work, "rework flag must be set");

        // The old, finished agent must not undo the move.
        let changes = store
            .apply_agent_states(board.id, &[update("done")])
            .expect("done after rework");
        assert!(changes.is_empty(), "unexpected changes: {changes:?}");
        let item = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert_eq!(item.status, Status::InProgress);

        // The agent picks it up again; that acknowledges the new run.
        store
            .apply_agent_states(board.id, &[update("working")])
            .expect("working");
        let item = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert!(!item.awaiting_agent_work);

        // A later completion moves to Review again.
        store
            .apply_agent_states(board.id, &[update("done")])
            .expect("done again");
        let item = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert_eq!(item.status, Status::Review);
    }

    #[test]
    fn unblocking_waits_for_the_agent_to_acknowledge() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("unblock me", Some(2)), None)
            .expect("item");
        store.move_item(board.id, &item.key, Status::Ready).unwrap();
        store
            .start_item_link(board.id, &item.key, "w9", "w9:p1", None, "scrum-s-1")
            .unwrap();
        store
            .move_item(board.id, &item.key, Status::Blocked)
            .unwrap();
        store
            .unblock_item(board.id, &item.key, Some("resume"), Some("w1:p1"))
            .unwrap();

        let item = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert!(item.awaiting_agent_work);

        let update = |status: &str| AgentStateUpdate {
            pane_id: Some("w9:p1".to_string()),
            agent_name: Some("scrum-s-1".to_string()),
            status: AgentStatus::parse(status),
        };
        let changes = store
            .apply_agent_states(board.id, &[update("done")])
            .expect("stale done");
        assert!(changes.is_empty());
        assert_eq!(
            store.get_item(board.id, &item.key).unwrap().unwrap().status,
            Status::InProgress
        );
    }
}
