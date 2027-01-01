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
    /// What an id is of is in the name of its column.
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

#[cfg(test)]
mod tests {
    use super::*;

    use std::collections::BTreeSet;

    use crate::domain::Item;
    use crate::store::sqlite::test_support::*;

    /// A new column has to be looked after as well, or the board may use what is in there for
    /// somebody else's workspace.
    #[test]
    fn every_column_with_an_id_of_herdr_has_its_place() {
        let store = store();
        let mut stmt = store
            .conn
            .prepare(
                "SELECT t.name, c.name FROM sqlite_master t, pragma_table_info(t.name) c
                 WHERE t.type = 'table'",
            )
            .expect("the schema");
        let columns = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)));
        let columns = columns
            .expect("its columns")
            .map(|column| column.expect("a column"));
        let of_herdr = |(table, column): &(String, String)| {
            let name = column.trim_end_matches("_id");
            let is_id = ["workspace", "tab", "pane"]
                .iter()
                .any(|it| name.ends_with(it));
            // What an old version has left there is not used.
            is_id && (table.as_str(), column.as_str()) != ("board", "workspace_id")
        };
        let in_schema: BTreeSet<(String, String)> = columns.filter(of_herdr).collect();

        let places = places();
        let known = places.iter().flat_map(|place| {
            let columns = place.columns.iter();
            columns.map(|column| (place.table.to_string(), column.to_string()))
        });
        assert_eq!(known.collect::<BTreeSet<_>>(), in_schema);
    }

    fn ids(recorded: &[RecordedId]) -> Vec<(&str, IdOf)> {
        recorded.iter().map(|it| (it.id.as_str(), it.of)).collect()
    }

    #[test]
    fn what_is_on_record_says_who_was_there_and_when() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "first");
        start_test_review(&mut store, board.id, &item.key);
        let started = "UPDATE item_event SET at = '2026-12-01T10:00:00Z' WHERE kind = 'started'";
        store.conn.execute(started, []).expect("age the start");

        let recorded = store.recorded_ids(&this_server()).expect("ids");

        let expected = [
            ("w9", IdOf::Workspace),
            ("w9:p1", IdOf::Pane),
            ("w10", IdOf::Workspace),
            ("w10:t1", IdOf::Tab),
            ("w10:p1", IdOf::Pane),
        ];
        assert_eq!(ids(&recorded), expected);
        assert!(
            recorded
                .iter()
                .all(|it| it.item == Some((item.key.clone(), "first".into())))
        );
        assert!(recorded.iter().all(|it| it.board_name == board.name));
        assert_eq!(recorded[1].workspace(), "w9");
        assert_eq!(recorded[1].agent.as_deref(), Some("scrum-s-1"));
        assert_eq!(recorded[1].at, "2026-12-01T10:00:00Z".parse().ok());
        assert_eq!(recorded[4].agent.as_deref(), Some("review-s-1"));
        assert!(recorded[4].at > recorded[1].at);
    }

    #[test]
    fn ids_of_another_session_are_not_those_of_this_one() {
        for (link, round, is_here) in whereabouts() {
            let mut store = store();
            let board = board(&mut store);
            let item = item_in_review(&mut store, board.id, "first");
            start_test_review(&mut store, board.id, &item.key);
            link_in_session(&store, item.id, link.as_deref());
            rounds_in_session(&store, item.id, round.as_deref());

            let has = |socket: &str, id| {
                let recorded = store.recorded_ids(socket).expect("ids");
                ids(&recorded).contains(&id)
            };
            let pane = ("w10:p1", IdOf::Pane);
            assert_eq!(has(&this_server(), pane), is_here, "{link:?} {round:?}");
            assert_eq!(has(ELSEWHERE.expect("one"), pane), !is_here);
        }
    }

    /// It has no time of its own on record.
    #[test]
    fn the_shared_workspace_is_known_from_the_last_start_in_it() {
        let mut store = store();
        let board = board(&mut store);
        let bind = "INSERT INTO board_workspace (board_id, herdr_socket, workspace_id)
                    VALUES (?1, ?2, 'w9')";
        store
            .conn
            .execute(bind, params![board.id, this_server()])
            .expect("bind");
        let shared = |store: &Store| {
            let mut recorded = store.recorded_ids(&this_server()).expect("ids");
            recorded.retain(|it| it.item.is_none());
            assert_eq!(ids(&recorded), [("w9", IdOf::Workspace)]);
            recorded.remove(0).at
        };
        assert_eq!(shared(&store), None);

        let item = item_in_review(&mut store, board.id, "first");
        let link = store.agent_pane(&item).expect("pane").expect("its pane");
        assert_eq!(shared(&store), Some(link.seen_at));
        link_in_session(&store, item.id, ELSEWHERE);
        assert_eq!(shared(&store), None);
    }

    fn link(store: &Store, item: &Item) -> (Option<String>, Option<String>) {
        let item = store
            .get_item_by_id(item.board_id, item.id)
            .expect("look up");
        let item = item.expect("the item");
        (item.workspace_id, item.pane_id)
    }

    #[test]
    fn an_id_that_is_gone_is_marked_once() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "first");
        start_test_review(&mut store, board.id, &item.key);
        let socket = this_server();
        assert_eq!(store.herdr_run(&socket).expect("run"), None);
        let seen = SeenWorkspaces::from([("w10".to_string(), SeenWorkspace::default())]);
        let of = |store: &Store| store.herdr_run(&socket).expect("run").expect("a run");

        let recorded = store.recorded_ids(&socket).expect("ids");
        let gone: Vec<&RecordedId> = recorded
            .iter()
            .filter(|it| it.workspace() == "w9")
            .collect();
        let run = store.follow_herdr_run(&socket, None, "first", &gone, &seen);
        run.expect("follow");

        let marked = |id: &str| Some(format!("gone:{id}"));
        assert_eq!(link(&store, &item), (marked("w9"), marked("w9:p1")));
        let left = store.recorded_ids(&socket).expect("ids");
        assert!(left.iter().all(|it| it.workspace() == "w10"), "{left:?}");
        assert_eq!(
            (of(&store).id, of(&store).workspaces),
            ("first".to_string(), seen.clone())
        );

        // Somebody who had looked at the same time has nothing to add.
        let all: Vec<&RecordedId> = recorded.iter().collect();
        let late = store.follow_herdr_run(&socket, None, "first", &all, &SeenWorkspaces::new());
        late.expect("follow");
        assert_eq!(store.recorded_ids(&socket).expect("ids"), left);
        assert_eq!(of(&store).workspaces, seen);

        // Nor does one that still has the run before.
        store
            .follow_herdr_run(&socket, Some("first"), "second", &[], &seen)
            .expect("follow");
        let none = SeenWorkspaces::new();
        store
            .record_seen_workspaces(&socket, "first", &none)
            .expect("record");
        assert_eq!(of(&store).workspaces, seen);
        store
            .record_seen_workspaces(&socket, "second", &none)
            .expect("record");
        assert_eq!(
            (of(&store).id, of(&store).workspaces),
            ("second".to_string(), none)
        );
    }

    /// Somebody may have linked the item to another agent after the ids were read.
    #[test]
    fn a_link_that_was_made_since_is_not_marked() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "first");
        let recorded = store.recorded_ids(&this_server()).expect("ids");
        let (workspace, pane) = (Some("w30"), Some("w30:p1"));
        store
            .link_item(board.id, &item.key, workspace, pane, None, None)
            .expect("link");

        let gone: Vec<&RecordedId> = recorded.iter().collect();
        let run = store.follow_herdr_run(&this_server(), None, "first", &gone, &BTreeMap::new());
        run.expect("follow");

        let new = (workspace.map(String::from), pane.map(String::from));
        assert_eq!(link(&store, &item), new);
    }
}
