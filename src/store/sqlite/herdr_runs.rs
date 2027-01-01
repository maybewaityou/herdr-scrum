//! From which run of a Herdr server the ids on record are, and what it showed under them.
//!
//! Herdr restores its workspaces with their ids, but once it has started again, it gives those of
//! closed ones to new ones. A pane or tab has the id of the workspace that it was opened in in
//! front of its own, and within a workspace no id comes back. So all that has to be known about an
//! id is whether its workspace is still the same.
//!
//! An id that is not known to be the same any more is marked instead of removed. Herdr has nothing
//! that is called like that, so for everybody who asks it, the pane, tab or workspace is closed.

use std::borrow::Cow;
use std::collections::BTreeMap;

use jiff::Timestamp;
use rusqlite::types::{Null, Type};
use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use super::agents::{LINK_SERVER, in_session, round_server, this_server};
use super::error::StoreError;
use super::{Store, now_rfc3339, parse_rfc3339};

/// In front of an id that may be somebody else's by now.
const GONE: &str = "gone:";

/// A run of a Herdr server, as somebody saw it the last time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HerdrRun {
    /// See [`Herdr::run`](crate::herdr::Herdr::run).
    pub id: String,
    /// All that was on record at this time was of this run.
    pub seen_at: Timestamp,
    pub workspaces: SeenWorkspaces,
}

/// The workspaces with something on record, by their ids.
pub type SeenWorkspaces = BTreeMap<String, SeenWorkspace>;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeenWorkspace {
    pub label: Option<String>,
    /// Those in its panes, by the ids of these.
    pub agents: BTreeMap<String, SeenAgent>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeenAgent {
    pub name: Option<String>,
    /// What the agent itself calls its session.
    pub session: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdOf {
    Workspace,
    Tab,
    Pane,
}

/// An id that Herdr has given to something, and where it is on record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedId {
    pub id: String,
    pub of: IdOf,
    /// Who was in there.
    pub agent: Option<String>,
    /// The key and the title of the item that it was for. `None` for the shared workspace of a
    /// board.
    pub item: Option<(String, String)>,
    pub board_name: String,
    /// It was the right one at this time, as far as this is known.
    pub at: Option<Timestamp>,
    table: &'static str,
    column: &'static str,
    row: i64,
}

impl RecordedId {
    pub fn workspace(&self) -> &str {
        workspace_of(&self.id)
    }
}

/// The workspace that a pane or a tab was opened in, and a workspace itself.
pub fn workspace_of(id: &str) -> &str {
    id.split(':').next().unwrap_or(id)
}

/// What Herdr called a pane, whether or not its id may be somebody else's by now.
pub(super) fn original_id(id: &str) -> &str {
    id.strip_prefix(GONE).unwrap_or(id)
}

/// Where ids are on record.
struct Place {
    table: &'static str,
    /// SQL: the table as `t`, with the item as `i` or the board as `b`.
    rows: &'static str,
    /// SQL: the Herdr server that the ids are of.
    server: Cow<'static, str>,
    /// SQL: when they were recorded.
    at: Cow<'static, str>,
    /// SQL: the agent in the pane.
    agent: &'static str,
    /// The last one is that of the pane, if there is one.
    columns: &'static [&'static str],
}

const LINKED_AT: &str = "(SELECT e.at FROM item_event e
                          WHERE e.item_id = i.id AND e.kind IN ('created', 'started', 'linked')
                          ORDER BY e.id DESC LIMIT 1)";

fn places() -> [Place; 11] {
    let of_item = |table, rows, server, at, agent, columns| Place {
        table,
        rows,
        server,
        at: Cow::Borrowed(at),
        agent,
        columns,
    };
    let round = |socket: &str| Cow::Owned(round_server(socket));
    let finalize = "item_finalize t JOIN item i ON i.id = t.item_id";
    let ahead = "merge_ahead t JOIN item i ON i.id = t.item_id";
    // No time is on record for it, but it was the right one when an agent started in there.
    let used_at = format!(
        "(SELECT max({LINKED_AT}) FROM item i
          WHERE i.board_id = t.board_id AND i.workspace_id = t.workspace_id AND {})",
        in_session(LINK_SERVER),
    );
    [
        of_item(
            "item",
            "item t JOIN item i ON i.id = t.id",
            LINK_SERVER.into(),
            LINKED_AT,
            "t.agent_name",
            &["workspace_id", "tab_id", "pane_id"],
        ),
        of_item(
            "item_review",
            "item_review t JOIN item i ON i.id = t.item_id",
            round("t.herdr_socket"),
            "t.requested_at",
            "t.reviewer_agent",
            &["reviewer_workspace", "reviewer_tab", "reviewer_pane"],
        ),
        of_item(
            "item_finalize",
            finalize,
            round("t.herdr_socket"),
            "COALESCE(t.briefed_at, t.requested_at)",
            "t.agent",
            &["workspace_id", "tab_id", "pane_id"],
        ),
        of_item(
            "item_finalize",
            finalize,
            round("t.herdr_socket"),
            "t.opened_at",
            "NULL",
            &["start_workspace_id", "start_tab_id"],
        ),
        of_item(
            "item_check",
            "item_check t JOIN item i ON i.id = t.item_id",
            round("t.herdr_socket"),
            "t.opened_at",
            "NULL",
            &["workspace_id", "tab_id"],
        ),
        of_item(
            "auto_review",
            "auto_review t JOIN item i ON i.id = t.item_id",
            round("t.herdr_socket"),
            "t.opened_at",
            "NULL",
            &["workspace_id", "tab_id"],
        ),
        of_item(
            "queued_start",
            "queued_start t JOIN item i ON i.id = t.item_id",
            "t.herdr_socket".into(),
            "t.opened_at",
            "NULL",
            &["start_workspace_id", "start_tab_id"],
        ),
        of_item(
            "report_attempt",
            "report_attempt t JOIN item i ON i.id = t.item_id",
            "t.herdr_socket".into(),
            "t.begun_at",
            "NULL",
            &["workspace_id", "tab_id"],
        ),
        of_item(
            "merge_ahead",
            ahead,
            "t.herdr_socket".into(),
            "COALESCE(t.briefed_at, t.started_at)",
            "t.agent",
            &["workspace_id", "tab_id", "pane_id"],
        ),
        of_item(
            "merge_ahead",
            ahead,
            "t.herdr_socket".into(),
            "t.started_at",
            "NULL",
            &["start_tab_id"],
        ),
        Place {
            table: "board_workspace",
            rows: "board_workspace t",
            // An older version did not say which.
            server: "NULLIF(t.herdr_socket, '')".into(),
            at: used_at.into(),
            agent: "NULL",
            columns: &["workspace_id"],
        },
    ]
}

impl Place {
    /// The ids in one column that are of the Herdr server `?2`, unless they are marked.
    fn query(&self, column: &str) -> String {
        let Self {
            table,
            rows,
            server,
            at,
            agent,
            ..
        } = self;
        let (item, board) = match *table {
            "board_workspace" => ("NULL, NULL", "t.board_id"),
            _ => ("i.key, i.title", "i.board_id"),
        };
        let here = in_session(server);
        format!(
            "SELECT t.rowid, t.{column}, {agent}, {item}, b.name, {at}
             FROM {rows} JOIN board b ON b.id = {board}
             WHERE t.{column} IS NOT NULL AND t.{column} NOT LIKE '{GONE}%' AND {here}"
        )
    }
}

fn map_recorded(
    row: &Row<'_>,
    table: &'static str,
    column: &'static str,
) -> rusqlite::Result<RecordedId> {
    let at: Option<String> = row.get(6)?;
    let key: Option<String> = row.get(3)?;
    let title: Option<String> = row.get(4)?;
    Ok(RecordedId {
        id: row.get(1)?,
        of: match column {
            _ if column.contains("workspace") => IdOf::Workspace,
            _ if column.contains("tab") => IdOf::Tab,
            _ => IdOf::Pane,
        },
        agent: row.get(2)?,
        item: key.zip(title),
        board_name: row.get(5)?,
        at: at.as_deref().and_then(parse_rfc3339),
        table,
        column,
        row: row.get(0)?,
    })
}

impl Store {
    /// The run of the Herdr server on `socket` that the ids on record are of. `None` if nobody has
    /// looked yet, as after the upgrade to the version that does.
    pub fn herdr_run(&self, socket: &str) -> Result<Option<HerdrRun>, StoreError> {
        let run = self
            .conn
            .prepare_cached(
                "SELECT run, seen_at, seen_json FROM herdr_run WHERE herdr_socket = ?1",
            )?
            .query_row([socket], |row| {
                let (seen_at, seen): (String, String) = (row.get(1)?, row.get(2)?);
                let unreadable = |column, error: Box<dyn std::error::Error + Send + Sync>| {
                    rusqlite::Error::FromSqlConversionFailure(column, Type::Text, error)
                };
                Ok(HerdrRun {
                    id: row.get(0)?,
                    seen_at: seen_at
                        .parse()
                        .map_err(|e: jiff::Error| unreadable(1, e.into()))?,
                    workspaces: serde_json::from_str(&seen).map_err(|e| unreadable(2, e.into()))?,
                })
            });
        Ok(run.optional()?)
    }

    /// Every id of the Herdr server on `socket` that is on record, unless it is known to be
    /// somebody else's.
    pub fn recorded_ids(&self, socket: &str) -> Result<Vec<RecordedId>, StoreError> {
        let mut ids = Vec::new();
        for place in places() {
            for column in place.columns {
                let mut stmt = self.conn.prepare_cached(&place.query(column))?;
                let rows = stmt.query_map(params![Null, socket, this_server()], |row| {
                    map_recorded(row, place.table, column)
                })?;
                for id in rows {
                    ids.push(id?);
                }
            }
        }
        Ok(ids)
    }

    /// Take down that the server on `socket` is in the run `id` now, in which the ids `gone` are
    /// not those that were recorded, and how the workspaces of all others look. `known` is the run
    /// that was on record when this was found out. If it is another one by now, somebody else has
    /// done all this, and nothing changes.
    pub fn follow_herdr_run(
        &mut self,
        socket: &str,
        known: Option<&str>,
        id: &str,
        gone: &[&RecordedId],
        workspaces: &SeenWorkspaces,
    ) -> Result<(), StoreError> {
        let tx = self.write_tx()?;
        let run = "SELECT run FROM herdr_run WHERE herdr_socket = ?1";
        let run: Option<String> = tx.query_row(run, [socket], |row| row.get(0)).optional()?;
        if run.as_deref() != known {
            return Ok(());
        }
        for RecordedId {
            id,
            table,
            column,
            row,
            ..
        } in gone
        {
            tx.execute(
                &format!(
                    "UPDATE {table} SET {column} = '{GONE}' || {column}
                     WHERE rowid = ?1 AND {column} = ?2"
                ),
                params![row, id],
            )?;
        }
        tx.execute(
            "INSERT INTO herdr_run (herdr_socket, run, seen_at, seen_json) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (herdr_socket) DO UPDATE
             SET run = excluded.run, seen_at = excluded.seen_at, seen_json = excluded.seen_json",
            params![socket, id, now_rfc3339(), to_json(workspaces)],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Take down how the workspaces look in the run `id`, unless Herdr has started again since.
    pub fn record_seen_workspaces(
        &mut self,
        socket: &str,
        id: &str,
        workspaces: &SeenWorkspaces,
    ) -> Result<(), StoreError> {
        let tx = self.write_tx()?;
        tx.execute(
            "UPDATE herdr_run SET seen_at = ?1, seen_json = ?2 WHERE herdr_socket = ?3 AND run = ?4",
            params![now_rfc3339(), to_json(workspaces), socket, id],
        )?;
        tx.commit()?;
        Ok(())
    }
}

fn to_json(workspaces: &SeenWorkspaces) -> String {
    serde_json::to_string(workspaces).expect("names and labels")
}
