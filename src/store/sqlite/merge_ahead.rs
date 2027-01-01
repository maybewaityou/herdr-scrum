//! What the Merge Queue has Prepared Ahead: the next item, merged and tested on top of the one
//! that is still being merged.
//!
//! The round of the item stays `queued` meanwhile. When its turn comes, and what was prepared
//! counts, [`Store::start_finalize`] makes that the pending round.

use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use super::agents::{LINK_SERVER, round_on_this_server, this_server};
use super::error::StoreError;
use super::finalize::{FINALIZE_COLUMNS, MERGES, map_finalize};
use super::{Store, UnusedTab, clean_text, now_rfc3339};
use crate::domain::short_commit;
use crate::domain::{AheadState, EventKind, ItemFinalize, MergeAhead, Message, event_note};

const COLUMNS: &str = "a.id, a.item_id, a.finalize_id, a.after_id, first.key AS after, \
                       a.started_from, a.built_on, a.checkout, a.state, a.started_at, a.briefed_at, a.agent, \
                       a.pane_id, a.workspace_id, a.tab_id, a.token, a.note, a.needs_rework, \
                       a.start_tab_id";
const TABLES: &str = "merge_ahead a
     JOIN item_finalize before ON before.id = a.after_id
     JOIN item first ON first.id = before.item_id";

/// SQL condition: what the row `a` has prepared may still count.
const IS_OPEN: &str = "a.state IN ('starting','preparing','ready','failed')";

/// The next item of the Merge Queue, which is about to be Prepared Ahead.
#[derive(Debug, Clone)]
pub struct NewMergeAhead<'a> {
    /// The queued round of the item, and the pending one of the item before it.
    pub finalize_id: i64,
    pub after_id: i64,
    pub started_from: &'a str,
    pub built_on: &'a str,
    pub checkout: &'a str,
}

/// The Finalizer that prepares an item ahead.
#[derive(Debug, Clone)]
pub struct AheadAgent<'a> {
    pub agent: &'a str,
    pub pane_id: &'a str,
    pub workspace_id: &'a str,
    pub tab_id: Option<&'a str>,
    pub token: &'a str,
}

/// A commit that an item was tested on top of, and that may never have got into its Base Branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltOn {
    /// The item whose commit it is.
    pub key: String,
    pub commit: String,
    /// Where the item was before that.
    pub started_from: String,
}

fn map_ahead(row: &Row<'_>) -> rusqlite::Result<MergeAhead> {
    let state: String = row.get("state")?;
    Ok(MergeAhead {
        id: row.get("id")?,
        item_id: row.get("item_id")?,
        finalize_id: row.get("finalize_id")?,
        after_id: row.get("after_id")?,
        after: row.get("after")?,
        started_from: row.get("started_from")?,
        built_on: row.get("built_on")?,
        checkout: row.get("checkout")?,
        state: AheadState::parse(&state).unwrap_or(AheadState::Void),
        started_at: row.get("started_at")?,
        briefed_at: row.get("briefed_at")?,
        agent: row.get("agent")?,
        pane_id: row.get("pane_id")?,
        workspace_id: row.get("workspace_id")?,
        tab_id: row.get("tab_id")?,
        token: row.get("token")?,
        note: row.get("note")?,
        needs_rework: row.get("needs_rework")?,
        start_tab_id: row.get("start_tab_id")?,
    })
}

fn find(conn: &Connection, condition: &str, id: i64) -> Result<Option<MergeAhead>, StoreError> {
    let query =
        format!("SELECT {COLUMNS} FROM {TABLES} WHERE {condition} ORDER BY a.id DESC LIMIT 1");
    Ok(conn.query_row(&query, [id], map_ahead).optional()?)
}

fn record(
    tx: &Transaction<'_>,
    id: i64,
    kind: EventKind,
    note: Option<&str>,
) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO item_event (item_id, at, kind, note)
         SELECT item_id, ?2, ?3, ?4 FROM merge_ahead WHERE id = ?1",
        params![id, now_rfc3339(), kind.as_str(), note],
    )?;
    Ok(())
}

/// What the Finalizer with this `token` prepares or has prepared ahead, as long as it may count.
pub(super) fn ahead_with_token(
    conn: &Connection,
    item_id: i64,
    token: &str,
) -> Result<Option<MergeAhead>, StoreError> {
    let query = format!(
        "SELECT {COLUMNS} FROM {TABLES}
         WHERE a.item_id = ?1 AND a.token = ?2 AND {IS_OPEN}"
    );
    let ahead = conn.query_row(&query, params![item_id, token], map_ahead);
    Ok(ahead.optional()?)
}

/// It is the item's turn, and what was prepared in the state `ahead.state` counts. `false` if
/// that has changed meanwhile. The Finalizer has had its brief as long as before.
pub(super) fn use_ahead(tx: &Transaction<'_>, ahead: &MergeAhead) -> Result<bool, StoreError> {
    let used = tx.execute(
        "UPDATE merge_ahead SET state = 'used' WHERE id = ?1 AND state = ?2",
        params![ahead.id, ahead.state.as_str()],
    )?;
    tx.execute(
        "UPDATE item_finalize
         SET briefed_at = (SELECT briefed_at FROM merge_ahead WHERE id = ?1)
         WHERE id = ?2 AND ?3",
        params![ahead.id, ahead.finalize_id, used == 1],
    )?;
    Ok(used == 1)
}

impl Store {
    /// The item that is being merged, with its key, if there is only one and its Finalizer has
    /// begun to test. Before that it brings the Base Branch in, and one that has nothing to test
    /// is done too soon to prepare anything.
    pub fn merge_under_test(
        &self,
        board_id: i64,
    ) -> Result<Option<(String, ItemFinalize)>, StoreError> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT i.key, {FINALIZE_COLUMNS},
                    f.state = 'pending' AND EXISTS (
                      SELECT 1 FROM finalizer_test t
                      WHERE t.finalize_id = f.id AND t.started_at IS NOT NULL) AS is_tested
             FROM item_finalize f JOIN item i ON i.id = f.item_id
             WHERE i.board_id = ?1 AND EXISTS (
               SELECT 1 FROM item_finalize m WHERE m.id = f.id AND {MERGES})"
        ))?;
        let rows = stmt.query_map([board_id], |row| {
            let merging = (row.get("key")?, map_finalize(row)?);
            Ok((merging, row.get::<_, bool>("is_tested")?))
        })?;
        let mut merging = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        let only = merging.pop().filter(|_| merging.is_empty());
        Ok(only.and_then(|(merging, is_tested)| is_tested.then_some(merging)))
    }

    /// Set out to prepare an item ahead. `None` if it is not up to the caller: another process
    /// was faster, its turn has come, or it was prepared on top of the same commit before.
    pub fn begin_ahead(&mut self, new: NewMergeAhead<'_>) -> Result<Option<i64>, StoreError> {
        let tx = self.write_tx()?;
        let begun = tx.execute(
            &format!(
                "INSERT INTO merge_ahead
                   (item_id, finalize_id, after_id, started_from, built_on, checkout, state,
                    started_at, herdr_socket)
                 SELECT f.item_id, f.id, ?2, ?3, ?4, ?5, 'starting', ?6, ?7
                 FROM item_finalize f JOIN item i ON i.id = f.item_id
                 WHERE f.id = ?1 AND f.state = 'queued' AND f.opened_at IS NULL
                   AND EXISTS (SELECT 1 FROM item_finalize WHERE id = ?2 AND state = 'pending')
                   AND NOT EXISTS (SELECT 1 FROM merge_ahead
                                   WHERE finalize_id = ?1 AND built_on = ?4
                                     AND NOT (state = 'void' AND note = ?8))
                   AND NOT EXISTS (SELECT 1 FROM merge_ahead a JOIN item o ON o.id = a.item_id
                                   WHERE o.board_id = i.board_id AND {IS_OPEN})"
            ),
            params![
                new.finalize_id,
                new.after_id,
                new.started_from,
                new.built_on,
                new.checkout,
                now_rfc3339(),
                this_server(),
                event_note::AHEAD_CONFIG_UNREADABLE,
            ],
        )?;
        let id = tx.last_insert_rowid();
        // A name of its own, so that nothing that an earlier one has left is in the way.
        tx.execute(
            "UPDATE merge_ahead SET checkout = checkout || '-' || id WHERE id = ?1 AND ?2",
            params![id, begun == 1],
        )?;
        tx.commit()?;
        Ok((begun == 1).then_some(id))
    }

    /// Give it back, because no tab could be opened: somebody else may try again.
    pub fn forget_ahead(&self, id: i64) -> Result<(), StoreError> {
        let delete = "DELETE FROM merge_ahead WHERE id = ?1 AND state = 'starting'";
        self.conn.execute(delete, [id])?;
        Ok(())
    }

    /// The tab that starts it, or none once that is closed.
    pub fn set_ahead_start_tab(&self, id: i64, tab_id: Option<&str>) -> Result<(), StoreError> {
        let update = "UPDATE merge_ahead SET start_tab_id = ?2 WHERE id = ?1";
        self.conn.execute(update, params![id, tab_id])?;
        Ok(())
    }

    /// The Finalizer has a tab, and is about to be started there. `false` if nobody wants it any
    /// more.
    pub fn set_ahead_agent(&mut self, id: i64, agent: &AheadAgent<'_>) -> Result<bool, StoreError> {
        let tx = self.write_tx()?;
        let changed = tx.execute(
            "UPDATE merge_ahead
             SET agent = ?2, pane_id = ?3, workspace_id = ?4, tab_id = ?5, token = ?6,
                 herdr_socket = ?7
             WHERE id = ?1 AND state = 'starting'",
            params![
                id,
                agent.agent,
                agent.pane_id,
                agent.workspace_id,
                agent.tab_id,
                agent.token,
                this_server()
            ],
        )?;
        if let Some(ahead) = find(&tx, "a.id = ?1", id)?.filter(|_| changed == 1) {
            let on = [agent.agent, &ahead.after, short_commit(&ahead.built_on)];
            let note = Message::new(event_note::PREPARES_AHEAD, on.map(str::to_string));
            record(&tx, id, EventKind::PreparingAhead, Some(&note.to_string()))?;
        }
        tx.commit()?;
        Ok(changed == 1)
    }

    /// The Finalizer has its brief. `false` if nobody wants it any more.
    pub fn ahead_is_briefed(&self, id: i64) -> Result<bool, StoreError> {
        let changed = self.conn.execute(
            "UPDATE merge_ahead
             SET briefed_at = ?2, state = CASE state WHEN 'starting' THEN 'preparing' ELSE state END
             WHERE id = ?1 AND state <> 'void'",
            params![id, now_rfc3339()],
        )?;
        Ok(changed == 1)
    }

    pub fn merge_ahead(&self, id: i64) -> Result<Option<MergeAhead>, StoreError> {
        find(&self.conn, "a.id = ?1", id)
    }

    /// What is prepared for a round in the Merge Queue, as long as it may count.
    pub fn open_ahead(&self, finalize_id: i64) -> Result<Option<MergeAhead>, StoreError> {
        find(
            &self.conn,
            &format!("a.finalize_id = ?1 AND {IS_OPEN}"),
            finalize_id,
        )
    }

    /// Where the item of a round is merged and tested if it was Prepared Ahead. `None` if it is
    /// in the checkout of the item itself.
    pub fn used_ahead(&self, finalize_id: i64) -> Result<Option<MergeAhead>, StoreError> {
        find(
            &self.conn,
            "a.finalize_id = ?1 AND a.state = 'used'",
            finalize_id,
        )
    }

    /// What the Finalizer with this `token` prepares or has prepared ahead, as long as it may
    /// count.
    pub fn ahead_with_token(
        &self,
        item_id: i64,
        token: &str,
    ) -> Result<Option<MergeAhead>, StoreError> {
        ahead_with_token(&self.conn, item_id, token)
    }

    /// Why what the Finalizer with this `token` was preparing does not count any more.
    pub fn ahead_is_void_because(
        &self,
        item_id: i64,
        token: &str,
    ) -> Result<Option<String>, StoreError> {
        let query = "SELECT COALESCE(note, '') FROM merge_ahead
                     WHERE item_id = ?1 AND token = ?2 AND state = 'void'";
        let note = self
            .conn
            .query_row(query, params![item_id, token], |row| row.get(0));
        Ok(note.optional()?)
    }

    /// All of a board of which something may be left: a Finalizer, a tab or a checkout.
    pub fn aheads_to_look_after(&self, board_id: i64) -> Result<Vec<MergeAhead>, StoreError> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {COLUMNS} FROM {TABLES} JOIN item i ON i.id = a.item_id
             WHERE i.board_id = ?1 AND NOT a.is_removed ORDER BY a.id"
        ))?;
        let rows = stmt.query_map([board_id], map_ahead)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Where items of all boards were ever prepared, whether something is left there or not.
    pub fn ahead_checkouts(&self) -> Result<Vec<String>, StoreError> {
        let query = "SELECT DISTINCT checkout FROM merge_ahead";
        let mut stmt = self.conn.prepare_cached(query)?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The other Herdr session that its tabs are in, if they are not in this one.
    pub fn other_session_of_ahead(&self, id: i64) -> Result<Option<String>, StoreError> {
        let query = format!(
            "SELECT COALESCE(a.herdr_socket, {LINK_SERVER})
             FROM merge_ahead a JOIN item i ON i.id = a.item_id WHERE a.id = ?1"
        );
        self.other_session(&query, id)
    }

    /// Its tests have passed. `false` if that comes too late: it is the item's turn, or what was
    /// prepared does not count.
    pub fn ahead_is_ready(&mut self, id: i64, note: Option<&str>) -> Result<bool, StoreError> {
        self.end_ahead(id, "ready", note, false)
    }

    /// The Finalizer could not prepare it. `false` as for [`Self::ahead_is_ready`].
    pub fn ahead_has_failed(
        &mut self,
        id: i64,
        note: Option<&str>,
        needs_rework: bool,
    ) -> Result<bool, StoreError> {
        self.end_ahead(id, "failed", note, needs_rework)
    }

    fn end_ahead(
        &mut self,
        id: i64,
        state: &str,
        note: Option<&str>,
        needs_rework: bool,
    ) -> Result<bool, StoreError> {
        let tx = self.write_tx()?;
        let note = clean_text(note);
        let ended = tx.execute(
            "UPDATE merge_ahead SET state = ?2, note = ?3, needs_rework = ?4
             WHERE id = ?1 AND state IN ('starting','preparing')",
            params![id, state, note, needs_rework],
        )?;
        if let Some(ahead) = find(&tx, "a.id = ?1", id)?.filter(|_| ended == 1) {
            let passed = Message::new(event_note::PREPARED_AHEAD, [ahead.after]).to_string();
            let (kind, note) = match ahead.state {
                AheadState::Ready => (EventKind::PreparedAhead, Some(passed)),
                _ => (EventKind::PrepareAheadFailed, note),
            };
            record(&tx, id, kind, note.as_deref())?;
        }
        tx.commit()?;
        Ok(ended == 1)
    }

    /// What was prepared does not count, because of what the `note` says. `false` if that was
    /// known, or it has come to count already.
    pub fn void_ahead(&mut self, id: i64, note: &str) -> Result<bool, StoreError> {
        let tx = self.write_tx()?;
        let note = clean_text(Some(note));
        let voided = tx.execute(
            &format!(
                "UPDATE merge_ahead AS a SET state = 'void', note = ?2 WHERE id = ?1 AND {IS_OPEN}"
            ),
            params![id, note],
        )?;
        if voided == 1 {
            record(&tx, id, EventKind::PreparedAheadVoid, note.as_deref())?;
        }
        tx.commit()?;
        Ok(voided == 1)
    }

    /// Nothing is left of it on this computer.
    pub fn ahead_is_removed(&self, id: i64) -> Result<(), StoreError> {
        let update = "UPDATE merge_ahead SET is_removed = 1 WHERE id = ?1";
        self.conn.execute(update, [id])?;
        Ok(())
    }

    /// The tabs of this Herdr session that a preparation left open when it paused because
    /// `config.toml` could not be read, until the next sync closes them.
    pub fn paused_ahead_tabs(&self, board_id: i64) -> Result<Vec<UnusedTab>, StoreError> {
        let here = round_on_this_server("a.herdr_socket");
        let mut stmt = self.conn.prepare(&format!(
            "SELECT a.id, a.item_id, a.workspace_id, a.start_tab_id FROM merge_ahead a
             JOIN item i ON i.id = a.item_id
             WHERE i.board_id = ?1 AND a.start_tab_id IS NOT NULL
               AND a.state = 'void' AND a.note = ?3 AND {here}
             ORDER BY a.id"
        ))?;
        let rows = stmt.query_map(
            params![board_id, this_server(), event_note::AHEAD_CONFIG_UNREADABLE],
            |row| {
                Ok(UnusedTab {
                    id: row.get(0)?,
                    item_id: row.get(1)?,
                    workspace_id: row.get(2)?,
                    tab_id: row.get(3)?,
                })
            },
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Forget the tab of a paused preparation after it was closed (or was already gone).
    pub fn clear_ahead_start_tab(&self, id: i64) -> Result<(), StoreError> {
        let update = "UPDATE merge_ahead SET start_tab_id = NULL WHERE id = ?1";
        self.conn.execute(update, [id])?;
        Ok(())
    }

    /// Every commit of another item that this one was ever tested on top of.
    pub fn was_built_on(&self, item_id: i64) -> Result<Vec<BuiltOn>, StoreError> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT first.key, a.built_on, a.started_from FROM {TABLES} WHERE a.item_id = ?1"
        ))?;
        let rows = stmt.query_map([item_id], |row| {
            Ok(BuiltOn {
                key: row.get(0)?,
                commit: row.get(1)?,
                started_from: row.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Whether a round was prepared on top of this commit, whatever has become of it. Not
    /// counting one that was given back before anything was prepared because the settings
    /// could not be read, so that the next sync tries it again.
    pub fn was_prepared_on(&self, finalize_id: i64, commit: &str) -> Result<bool, StoreError> {
        let query = "SELECT EXISTS (SELECT 1 FROM merge_ahead
                                    WHERE finalize_id = ?1 AND built_on = ?2
                                      AND NOT (state = 'void' AND note = ?3))";
        let was = self.conn.query_row(
            query,
            params![finalize_id, commit, event_note::AHEAD_CONFIG_UNREADABLE],
            |row| row.get(0),
        )?;
        Ok(was)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::{Item, Status};
    use crate::store::sqlite::delete_board::tests::contents;
    use crate::store::sqlite::finalize::NewFinalize;
    use crate::store::sqlite::merge_queue::NewMerge;
    use crate::store::sqlite::test_support::*;
    use crate::store::{Tester, migrations};

    /// Items of a board that are accepted. The Finalizer of the first one is at work.
    struct Queue {
        store: Store,
        board_id: i64,
        items: Vec<Item>,
        rounds: Vec<i64>,
    }

    impl Queue {
        fn new(items: usize) -> Self {
            let mut store = store();
            let board_id = board(&mut store).id;
            let mut queue = Self {
                store,
                board_id,
                items: Vec::new(),
                rounds: Vec::new(),
            };
            for at in 1..=items {
                let item = item_in_review(&mut queue.store, board_id, &format!("item {at}"));
                let round = queue.store.queue_finalize(NewMerge {
                    board_id,
                    key: &item.key,
                    base_ref: Some("main"),
                    head_ref: Some("scrum/demo/item"),
                    worktree_path: Some("/tmp/wt"),
                    source_checkout: Some("/tmp/repo"),
                    accepted_commit: None,
                    auto_review: None,
                    chosen_agent: None,
                });
                queue.rounds.push(round.expect("accept").id);
                queue.items.push(item);
            }
            queue.merge(0, None).expect("start");
            queue
        }

        /// It is the turn of an item.
        fn merge(
            &mut self,
            at: usize,
            ahead: Option<&MergeAhead>,
        ) -> Result<ItemFinalize, StoreError> {
            self.store.claim_merge(self.rounds[at])?;
            self.store.start_finalize(NewFinalize {
                queued: Some(self.rounds[at]),
                board_id: self.board_id,
                key: &self.items[at].key,
                agent: "finalizer",
                pane_id: None,
                workspace_id: None,
                tab_id: None,
                token: "token",
                base_ref: Some("main"),
                head_ref: Some("scrum/demo/item"),
                worktree_path: Some("/tmp/wt"),
                source_checkout: Some("/tmp/repo"),
                auto_review: None,
                ahead,
            })
        }

        fn begin(&mut self, at: usize, built_on: &str) -> Option<i64> {
            let new = NewMergeAhead {
                finalize_id: self.rounds[at],
                after_id: self.rounds[0],
                started_from: "started",
                built_on,
                checkout: "/tmp/wt-ahead",
            };
            self.store.begin_ahead(new).expect("begin")
        }

        /// The second item is prepared, and its Finalizer has its brief.
        fn prepare(&mut self) -> i64 {
            let id = self.begin(1, "built-on").expect("nobody else does it");
            let agent = AheadAgent {
                agent: "preparer",
                pane_id: "w1:p5",
                workspace_id: "w1",
                tab_id: Some("w1:t5"),
                token: "ahead",
            };
            assert!(self.store.set_ahead_agent(id, &agent).expect("agent"));
            assert!(self.store.ahead_is_briefed(id).expect("brief"));
            id
        }

        fn ahead(&self, id: i64) -> MergeAhead {
            self.store.merge_ahead(id).expect("find").expect("there")
        }

        fn events(&self, kind: EventKind) -> Vec<String> {
            let events = self
                .store
                .events_for_item(self.items[1].id)
                .expect("events");
            let events = events.into_iter().filter(|it| it.kind == kind.as_str());
            events.map(|it| it.note.unwrap_or_default()).collect()
        }
    }

    #[test]
    fn only_one_item_is_prepared_at_a_time_and_once_on_top_of_a_commit() {
        let mut queue = Queue::new(3);
        assert_eq!(queue.begin(0, "one"), None, "it is being merged");
        let id = queue.begin(1, "one").expect("the next one");
        assert_eq!(queue.ahead(id).checkout, format!("/tmp/wt-ahead-{id}"));
        assert_eq!(queue.ahead(id).after, "S-1");
        assert_eq!([queue.begin(1, "two"), queue.begin(2, "one")], [None; 2]);

        // No tab could be opened: somebody else may try again.
        queue.store.forget_ahead(id).expect("forget");
        let id = queue.begin(1, "one").expect("again");
        assert!(queue.store.void_ahead(id, "over").expect("void"));
        assert!(!queue.store.void_ahead(id, "again").expect("known"));
        assert!(queue.store.was_prepared_on(queue.rounds[1], "one").unwrap());
        assert_eq!(queue.begin(1, "one"), None, "nobody tries that again");
        assert!(queue.begin(1, "two").is_some());

        let store = &queue.store;
        store.conn.execute("DELETE FROM merge_ahead", []).unwrap();
        queue
            .store
            .cancel_finalize(queue.board_id, "S-1", None)
            .unwrap();
        assert_eq!(queue.begin(1, "three"), None, "nothing is being merged");
    }

    #[test]
    fn an_item_shows_how_far_it_is_prepared_only_while_it_waits() {
        let mut queue = Queue::new(2);
        let shown = |queue: &Queue| {
            let round = queue.store.finalize_by_id(queue.rounds[1]).unwrap();
            let prepared = round.expect("a round").prepared_ahead;
            prepared.map(|it| (it.state, it.after, it.agent, it.note))
        };
        assert_eq!(shown(&queue), None);
        let id = queue.prepare();
        let (after, agent) = ("S-1".to_string(), Some("preparer".to_string()));
        let preparing = (AheadState::Preparing, after.clone(), agent.clone(), None);
        assert_eq!(shown(&queue), Some(preparing));
        assert!(queue.store.ahead_is_ready(id, Some("fine")).unwrap());
        let ready = (AheadState::Ready, after, agent, Some("fine".to_string()));
        assert_eq!(shown(&queue), Some(ready));
        assert!(
            !queue.store.ahead_has_failed(id, None, false).unwrap(),
            "once"
        );
        queue.store.void_ahead(id, "S-1 was not merged").unwrap();
        assert_eq!(shown(&queue), None);

        assert_eq!(
            queue.events(EventKind::PreparingAhead),
            ["preparer tests it on top of S-1, at built-o"]
        );
        assert_eq!(
            queue.events(EventKind::PreparedAhead),
            ["its tests have passed on top of S-1"]
        );
        assert_eq!(
            queue.events(EventKind::PreparedAheadVoid),
            ["S-1 was not merged"]
        );
        let why = queue
            .store
            .ahead_is_void_because(queue.items[1].id, "ahead");
        assert_eq!(why.unwrap().as_deref(), Some("S-1 was not merged"));
    }

    /// The turn of the item and the result of its Finalizer can come at the same moment.
    #[test]
    fn what_was_prepared_is_only_used_as_it_was_looked_at() {
        let mut queue = Queue::new(2);
        let id = queue.prepare();
        let looked_at = queue.ahead(id);
        queue.store.ahead_is_ready(id, None).unwrap();
        queue
            .store
            .fail_finalize(queue.board_id, "S-1", "token", None)
            .unwrap();
        let error = queue.merge(1, Some(&looked_at)).expect_err("changed");
        assert!(matches!(error, StoreError::PreparedOtherwise(key) if key == "S-2"));
        let round = queue
            .store
            .finalize_by_id(queue.rounds[1])
            .unwrap()
            .unwrap();
        assert!(round.is_starting(), "nothing was changed");

        let ready = queue.ahead(id);
        let round = queue.merge(1, Some(&ready)).expect("merge");
        assert!(round.is_pending());
        assert_eq!(
            (&round.briefed_at, round.prepared_ahead),
            (&ready.briefed_at, None)
        );
        let used = queue.store.used_ahead(round.id).unwrap().expect("used");
        assert_eq!((used.id, used.state), (id, AheadState::Used));
        assert_eq!(
            queue.store.open_ahead(round.id).unwrap().map(|it| it.id),
            None
        );
        assert!(!queue.store.void_ahead(id, "too late").unwrap());
        // Its token is that of an ordinary merge from here on.
        let item = queue.items[1].id;
        assert!(
            queue
                .store
                .ahead_with_token(item, "ahead")
                .unwrap()
                .is_none()
        );
        assert_eq!(
            queue.store.ahead_is_void_because(item, "ahead").unwrap(),
            None
        );
    }

    #[test]
    fn tests_of_a_finalizer_that_prepares_belong_to_the_merge_of_its_item() {
        let mut queue = Queue::new(2);
        let board_id = queue.board_id;
        assert!(queue.store.merge_under_test(board_id).unwrap().is_none());
        let test = queue
            .store
            .new_agent_test(board_id, Tester::Finalizer, "S-1", "token")
            .unwrap();
        assert!(queue.store.merge_under_test(board_id).unwrap().is_none());
        queue.store.begin_agent_test(test).unwrap();
        let merging = queue.store.merge_under_test(board_id).unwrap();
        assert_eq!(merging.map(|(key, _)| key).as_deref(), Some("S-1"));

        queue.prepare();
        let test = queue
            .store
            .new_agent_test(board_id, Tester::Finalizer, "S-2", "ahead")
            .unwrap();
        queue.store.begin_agent_test(test).unwrap();
        let round = "SELECT finalize_id FROM finalizer_test WHERE id = ?1";
        let round: i64 = queue
            .store
            .conn
            .query_row(round, [test], |row| row.get(0))
            .unwrap();
        assert_eq!(round, queue.rounds[1]);
        assert!(
            queue
                .store
                .new_agent_test(board_id, Tester::Finalizer, "S-2", "wrong")
                .is_err()
        );
    }

    #[test]
    fn whatever_is_left_is_looked_after_until_it_is_removed() {
        let mut queue = Queue::new(2);
        let id = queue.prepare();
        let left = |queue: &Queue| {
            let left = queue.store.aheads_to_look_after(queue.board_id).unwrap();
            left.into_iter().map(|it| it.id).collect::<Vec<_>>()
        };
        // Also if the item has gone elsewhere.
        let to = Status::InProgress;
        queue.store.move_item(queue.board_id, "S-2", to).unwrap();
        assert_eq!(left(&queue), [id]);
        queue.store.void_ahead(id, "over").unwrap();
        assert_eq!(left(&queue), [id]);
        queue.store.ahead_is_removed(id).unwrap();
        assert_eq!(left(&queue), [0; 0]);
        // Its files may still be there.
        let checkout = queue.ahead(id).checkout;
        assert_eq!(queue.store.ahead_checkouts().unwrap(), [checkout]);
        let built_on = BuiltOn {
            key: "S-1".to_string(),
            commit: "built-on".to_string(),
            started_from: "started".to_string(),
        };
        let item = queue.items[1].id;
        assert_eq!(queue.store.was_built_on(item).unwrap(), [built_on]);
    }

    #[test]
    fn migration_v65_keeps_everything_there_is() {
        let mut queue = Queue::new(2);
        queue.prepare();
        let store = queue.store;
        let mut rest = contents(&store);
        let before = "DROP TABLE merge_ahead; PRAGMA user_version = 64;";
        store.conn.execute_batch(before).expect("the old schema");
        migrations::migrate(&store.conn).expect("migrate");
        rest.insert("merge_ahead".to_string(), vec![]);
        assert_eq!(contents(&store), rest);
    }
}
