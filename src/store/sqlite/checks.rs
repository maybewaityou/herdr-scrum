//! Check rounds: runs of the Definition of Done checks of items that are In Progress or
//! in Review.
//!
//! Several processes work on a round: the one that moves the item, whichever
//! sync gets to open its tab, and the one in that tab. Every step therefore
//! only takes effect while the round is in the state it starts from, and says
//! whether it did.

use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use super::agents::{
    end_approval_wait, has_got_approval, other_server, round_on_this_server, round_server,
    this_server,
};
use super::dispatches::open_dispatch;
use super::error::StoreError;
use super::goals::insert_dod_check;
use super::items::query_item;
use super::{Store, now_rfc3339, parse_rfc3339};
use crate::domain::{CheckRound, CheckState, DodCheckResult, EventKind, Item, ItemChecks, Status};

const CHECK_COLUMNS: &str = "c.id, c.item_id, c.state, c.requested_at, c.opened_at, \
                             c.workspace_id, c.tab_id, c.head_commit, c.note, c.finished_at";

fn map_check(row: &Row<'_>) -> rusqlite::Result<CheckRound> {
    let state: String = row.get("state")?;
    Ok(CheckRound {
        id: row.get("id")?,
        item_id: row.get("item_id")?,
        state: CheckState::parse(&state).unwrap_or(CheckState::Cancelled),
        requested_at: row.get("requested_at")?,
        opened_at: row.get("opened_at")?,
        workspace_id: row.get("workspace_id")?,
        tab_id: row.get("tab_id")?,
        commit: row.get("head_commit")?,
        note: row.get("note")?,
        finished_at: row.get("finished_at")?,
        ahead: None,
    })
}

/// Ask for the checks of an item in Review, whose checkout is at `commit`.
///
/// A round that is still open serves the request, unless it already runs on something else.
/// A new one takes the place of the earlier ones.
pub(super) fn request_check(
    tx: &Transaction<'_>,
    item_id: i64,
    commit: Option<&str>,
) -> Result<CheckRound, StoreError> {
    let open = tx
        .query_row(
            &format!(
                "SELECT {CHECK_COLUMNS} FROM item_check c
                 WHERE c.item_id = ?1 AND c.state IN ('pending', 'running')"
            ),
            [item_id],
            map_check,
        )
        .optional()?;
    if let Some(open) = open
        && (open.state == CheckState::Pending
            || (commit.is_some() && open.commit.as_deref() == commit))
    {
        return Ok(open);
    }

    end_checks(tx, item_id, "replaced by a new request")?;
    tx.execute(
        "INSERT INTO item_check (item_id, requested_at) VALUES (?1, ?2)",
        params![item_id, now_rfc3339()],
    )?;
    let id = tx.last_insert_rowid();
    Ok(tx.query_row(
        &format!("SELECT {CHECK_COLUMNS} FROM item_check c WHERE c.id = ?1"),
        [id],
        map_check,
    )?)
}

/// Only what is In Progress or in Review can be checked, and only where the work is: that of an
/// item at another Machine comes here with its Completion Report.
fn guard_checkable(
    conn: &Connection,
    item: &Item,
    caller_pane: Option<&str>,
) -> Result<(), StoreError> {
    if item.status != Status::Review
        && let Some(dispatch) = open_dispatch(conn, item.id)?
    {
        let (key, machine) = (item.key.clone(), dispatch.machine);
        return Err(StoreError::CheckedElsewhere { key, machine });
    }
    if has_got_approval(item, caller_pane)
        || matches!(item.status, Status::InProgress | Status::Review)
    {
        return Ok(());
    }
    Err(StoreError::ItemNotCheckable {
        key: item.key.clone(),
        status: item.status,
    })
}

/// Let the check rounds so far count no longer, and end the open one for the reason in
/// `note`.
pub(super) fn end_checks(tx: &Transaction<'_>, item_id: i64, note: &str) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE item_check SET state = 'cancelled', finished_at = ?1, note = ?2
         WHERE item_id = ?3 AND state IN ('pending', 'running')",
        params![now_rfc3339(), note, item_id],
    )?;
    end_finished_checks(tx, item_id)
}

/// Let the finished check rounds count no longer, now that the item comes to Review: a
/// new commit may have followed them. An open one goes along, so that nobody runs the
/// same checks next to it.
pub(super) fn end_finished_checks(tx: &Transaction<'_>, item_id: i64) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE item_check SET superseded_at = ?1
         WHERE item_id = ?2 AND superseded_at IS NULL AND state NOT IN ('pending', 'running')",
        params![now_rfc3339(), item_id],
    )?;
    Ok(())
}

/// What the checks of the items of a board mean for their agents, by the id of the item. Items
/// without any are not among them.
///
/// Whether the process of such a round still exists is not known here. A sync ends those
/// whose process is gone before it asks for this.
pub(super) fn item_checks(
    conn: &Connection,
    board_id: i64,
) -> Result<HashMap<i64, ItemChecks>, StoreError> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT {CHECK_COLUMNS} FROM item_check c
             JOIN item i ON i.id = c.item_id
             WHERE i.board_id = ?1 AND c.superseded_at IS NULL
             ORDER BY c.id"
    ))?;
    let checks = stmt.query_map([board_id], |row| {
        let round = map_check(row)?;
        let checks = if round.is_under_way() {
            ItemChecks::Running
        } else {
            let ended = round.finished_at.as_deref().and_then(parse_rfc3339);
            ended.map_or(ItemChecks::None, ItemChecks::Ended)
        };
        Ok((round.item_id, checks))
    })?;
    Ok(checks.collect::<rusqlite::Result<_>>()?)
}

impl Store {
    /// The same outside of an Automatic Review, which only tests need.
    #[cfg(test)]
    pub fn request_check(
        &mut self,
        board_id: i64,
        key: &str,
        commit: Option<&str>,
    ) -> Result<CheckRound, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        if item.archived_at.is_some() {
            return Err(StoreError::ItemArchived(item.key));
        }
        if item.status != Status::Review {
            return Err(StoreError::ItemNotInReview(item.status));
        }
        let round = request_check(&tx, item.id, commit)?;
        tx.commit()?;
        Ok(round)
    }

    /// Ask for the checks of an item in Review anew, because the process that ran `round`, or
    /// waited for its turn to, is gone. `None` when another process was faster: it has asked
    /// already, or the result is not wanted any more.
    pub fn request_stopped_check(
        &mut self,
        round: &CheckRound,
    ) -> Result<Option<CheckRound>, StoreError> {
        let tx = self.write_tx()?;
        let is_as_seen: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM item_check
                            WHERE id = ?1 AND state = ?2 AND state IN ('pending', 'running'))",
            params![round.id, round.state.as_str()],
            |row| row.get(0),
        )?;
        if !is_as_seen {
            return Ok(None);
        }
        // One that is still pending would serve the request, and nobody would run it.
        end_checks(&tx, round.item_id, "replaced by a new request")?;
        let again = request_check(&tx, round.item_id, None)?;
        tx.commit()?;
        Ok(Some(again))
    }

    /// Refuse to have `item` checked as it is now, for whoever asks from `caller_pane`.
    pub fn guard_checkable(
        &self,
        item: &Item,
        caller_pane: Option<&str>,
    ) -> Result<(), StoreError> {
        guard_checkable(&self.conn, item, caller_pane)
    }

    /// Ask for the checks of an item that is In Progress or in Review, for whoever runs
    /// them at once. `caller_pane` is the Herdr pane the request comes from.
    ///
    /// The new round takes the place of the earlier ones, also of one that still runs. It is
    /// taken on already, so that no sync opens a tab for it while it waits for its turn.
    pub fn request_check_by_hand(
        &mut self,
        board_id: i64,
        key: &str,
        caller_pane: Option<&str>,
    ) -> Result<CheckRound, StoreError> {
        let tx = self.write_tx()?;
        let mut item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        if item.archived_at.is_some() {
            return Err(StoreError::ItemArchived(item.key));
        }
        guard_checkable(&tx, &item, caller_pane)?;
        end_approval_wait(&tx, &mut item)?;
        let round = request_check(&tx, item.id, None)?;
        let opened_at = round.opened_at.unwrap_or_else(now_rfc3339);
        tx.execute(
            "UPDATE item_check SET opened_at = ?1 WHERE id = ?2",
            params![opened_at, round.id],
        )?;
        tx.commit()?;
        Ok(CheckRound {
            opened_at: Some(opened_at),
            ..round
        })
    }

    /// Get to be the only process that opens a tab for a round.
    pub fn claim_check(&self, id: i64) -> Result<bool, StoreError> {
        let claimed = self.conn.execute(
            "UPDATE item_check SET opened_at = ?1
             WHERE id = ?2 AND state = 'pending' AND opened_at IS NULL",
            params![now_rfc3339(), id],
        )?;
        Ok(claimed == 1)
    }

    /// Give a claimed round back, because no tab could be opened.
    pub fn release_check(&self, id: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE item_check
             SET opened_at = NULL, workspace_id = NULL, tab_id = NULL, herdr_socket = NULL
             WHERE id = ?1 AND state = 'pending'",
            [id],
        )?;
        Ok(())
    }

    /// Give a claimed round back to the next sync while `config.toml` cannot be read,
    /// keeping the tab on record so that the next sync closes it.
    pub fn unclaim_check(&self, id: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE item_check SET opened_at = NULL
             WHERE id = ?1 AND state = 'pending' AND opened_at IS NOT NULL",
            [id],
        )?;
        Ok(())
    }

    pub fn set_check_tab(
        &self,
        id: i64,
        workspace_id: &str,
        tab_id: Option<&str>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE item_check SET workspace_id = ?1, tab_id = ?2, herdr_socket = ?3
             WHERE id = ?4",
            params![workspace_id, tab_id, this_server(), id],
        )?;
        Ok(())
    }

    /// Forget the tab of a round after it was closed (or was already gone).
    pub fn clear_check_tab(&self, id: i64) -> Result<(), StoreError> {
        self.conn
            .execute("UPDATE item_check SET tab_id = NULL WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Get to be the only process that runs the checks of a round.
    pub fn begin_check(&self, id: i64) -> Result<bool, StoreError> {
        let begun = self.conn.execute(
            "UPDATE item_check SET state = 'running' WHERE id = ?1 AND state = 'pending'",
            [id],
        )?;
        Ok(begun == 1)
    }

    pub fn set_check_commit(&self, id: i64, commit: Option<&str>) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE item_check SET head_commit = ?1 WHERE id = ?2",
            params![commit, id],
        )?;
        Ok(())
    }

    /// Whether anyone still waits for the result of a running round.
    pub fn check_is_running(&self, id: i64) -> Result<bool, StoreError> {
        self.check_is(id, CheckState::Running)
    }

    /// The same for one that waits for its turn.
    pub fn check_is_pending(&self, id: i64) -> Result<bool, StoreError> {
        self.check_is(id, CheckState::Pending)
    }

    fn check_is(&self, id: i64, state: CheckState) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM item_check WHERE id = ?1 AND state = ?2)",
            params![id, state.as_str()],
            |row| row.get(0),
        )?)
    }

    /// End a running round with its results. `not_run` are the checks that did not run because
    /// an earlier one failed.
    pub fn finish_check(
        &mut self,
        round: &CheckRound,
        results: &[DodCheckResult],
        not_run: usize,
    ) -> Result<bool, StoreError> {
        let state = if results.iter().all(|result| result.passed) {
            CheckState::Passed
        } else {
            CheckState::Failed
        };
        let tx = self.write_tx()?;
        let finished = tx.execute(
            "UPDATE item_check SET state = ?1, finished_at = ?2, head_commit = ?3
             WHERE id = ?4 AND state = 'running'",
            params![
                state.as_str(),
                now_rfc3339(),
                results.iter().find_map(|result| result.commit.as_deref()),
                round.id
            ],
        )?;
        if finished == 1 {
            insert_dod_check(&tx, round.item_id, results, not_run)?;
        }
        tx.commit()?;
        Ok(finished == 1)
    }

    /// End an open round that will never have a result.
    pub fn interrupt_check(&mut self, round: &CheckRound, note: &str) -> Result<bool, StoreError> {
        let tx = self.write_tx()?;
        let now = now_rfc3339();
        // The state it was seen in: a round that is running by now is fine.
        let interrupted = tx.execute(
            "UPDATE item_check SET state = 'cancelled', finished_at = ?1, note = ?2
             WHERE id = ?3 AND state = ?4",
            params![now, note, round.id, round.state.as_str()],
        )?;
        if interrupted == 1 {
            tx.execute(
                "INSERT INTO item_event (item_id, at, kind, note) VALUES (?1, ?2, ?3, ?4)",
                params![
                    round.item_id,
                    now,
                    EventKind::DodCheckInterrupted.as_str(),
                    note
                ],
            )?;
        }
        tx.commit()?;
        Ok(interrupted == 1)
    }

    /// The round that is about the item as it is now, open or finished. Leaving
    /// Review ends that, like for a review round. So does the way back from In Progress
    /// and, unless the round is still open, that to Review.
    pub fn current_check(&self, item_id: i64) -> Result<Option<CheckRound>, StoreError> {
        let mut round = self
            .conn
            .query_row(
                &format!(
                    "SELECT {CHECK_COLUMNS} FROM item_check c
                     WHERE c.item_id = ?1 AND c.superseded_at IS NULL
                     ORDER BY c.id DESC LIMIT 1"
                ),
                [item_id],
                map_check,
            )
            .optional()?;
        self.note_shown_places(&mut round)?;
        Ok(round)
    }

    /// Note in `rounds` how many runs were before each one when the Main Machine made this copy.
    /// On that Machine itself, the Check Queue says how many there are.
    fn note_shown_places<'a>(
        &self,
        rounds: impl IntoIterator<Item = &'a mut CheckRound>,
    ) -> Result<(), StoreError> {
        if self.is_copy {
            for round in rounds {
                round.ahead = self.shown_place(round)?;
            }
        }
        Ok(())
    }

    /// [`Store::current_check`] of every item on a board, by item id, whichever
    /// Herdr session its agent runs in.
    pub fn current_checks(&self, board_id: i64) -> Result<HashMap<i64, CheckRound>, StoreError> {
        let mut rounds = self.checks_where(board_id, None, "c.superseded_at IS NULL")?;
        self.note_shown_places(rounds.iter_mut().map(|(_, round)| round))?;
        Ok(rounds
            .into_iter()
            .map(|(_, round)| (round.item_id, round))
            .collect())
    }

    /// Rounds without a result, with the keys of their items and the Herdr session that
    /// has to see to them, if that is another one than this.
    pub fn open_checks(
        &self,
        board_id: i64,
    ) -> Result<Vec<(String, CheckRound, Option<String>)>, StoreError> {
        let server = round_server("c.herdr_socket");
        let mut stmt = self.conn.prepare(&format!(
            "SELECT i.key, {CHECK_COLUMNS}, {server} AS server FROM item_check c
             JOIN item i ON i.id = c.item_id
             WHERE i.board_id = ?1 AND c.state IN ('pending', 'running')
               AND i.archived_at IS NULL
             ORDER BY c.id"
        ))?;
        let rows = stmt.query_map([board_id], |row| {
            Ok((row.get("key")?, map_check(row)?, other_server(row)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Rounds whose tab, in this Herdr session, nobody needs any more. What a
    /// failed or interrupted one shows is of use until the item leaves Review or
    /// the board, or is checked again.
    pub fn checks_with_unused_tabs(&self, board_id: i64) -> Result<Vec<CheckRound>, StoreError> {
        let rounds = self.checks_where(
            board_id,
            Some(this_server()),
            "c.tab_id IS NOT NULL
             AND (c.state = 'passed' OR c.superseded_at IS NOT NULL OR i.archived_at IS NOT NULL
                  OR (c.state = 'pending' AND c.opened_at IS NULL))",
        )?;
        Ok(rounds.into_iter().map(|(_, round)| round).collect())
    }

    /// With a `server`, only those that it can know about.
    fn checks_where(
        &self,
        board_id: i64,
        server: Option<String>,
        condition: &str,
    ) -> Result<Vec<(String, CheckRound)>, StoreError> {
        let here = round_on_this_server("c.herdr_socket");
        let mut stmt = self.conn.prepare(&format!(
            "SELECT i.key, {CHECK_COLUMNS} FROM item_check c
             JOIN item i ON i.id = c.item_id
             WHERE i.board_id = ?1 AND ({condition}) AND (?2 IS NULL OR {here})
             ORDER BY c.id"
        ))?;
        let rows = stmt.query_map(params![board_id, server], |row| {
            Ok((row.get("key")?, map_check(row)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Results of checks that have passed on `commit`, from any earlier run.
    pub fn passed_checks(
        &self,
        item_id: i64,
        commit: &str,
    ) -> Result<Vec<DodCheckResult>, StoreError> {
        let mut results = self.checks_on(item_id, commit)?;
        results.retain(|result| result.passed);
        Ok(results)
    }

    /// Results of checks on `commit`, those of the last run at the end.
    pub fn checks_on(&self, item_id: i64, commit: &str) -> Result<Vec<DodCheckResult>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT payload_json FROM item_event
             WHERE item_id = ?1 AND kind = 'dod_checked' AND payload_json IS NOT NULL
             ORDER BY id",
        )?;
        let payloads = stmt.query_map([item_id], |row| row.get::<_, String>(0))?;
        let mut on_commit = Vec::new();
        for payload in payloads {
            let results: Vec<DodCheckResult> = serde_json::from_str(&payload?).unwrap_or_default();
            on_commit.extend(
                results
                    .into_iter()
                    .filter(|result| result.commit.as_deref() == Some(commit)),
            );
        }
        Ok(on_commit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::{Board, Item};
    use crate::store::sqlite::test_support::*;

    fn in_review() -> (Store, Board, Item) {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "work");
        (store, board, item)
    }

    fn result(text: &str, passed: bool, commit: Option<&str>) -> DodCheckResult {
        DodCheckResult {
            text: text.to_string(),
            command: "true".to_string(),
            passed,
            exit_code: Some(i32::from(!passed)),
            output: String::new(),
            commit: commit.map(str::to_string),
            machine: None,
        }
    }

    /// The other session that has to see to the only open round.
    fn up_to(store: &Store, board_id: i64) -> Option<String> {
        let mut open = store.open_checks(board_id).unwrap();
        assert_eq!(open.len(), 1);
        open.remove(0).2
    }

    fn state(store: &Store, item: &Item) -> Option<CheckState> {
        let round = store.current_check(item.id).expect("current round");
        round.map(|round| round.state)
    }

    #[test]
    fn one_process_opens_the_tab_and_one_runs_the_checks() {
        let (mut store, board, item) = in_review();
        let round = store.request_check(board.id, &item.key, None).unwrap();
        let again = store.request_check(board.id, &item.key, None).unwrap();
        assert_eq!(round, again, "still waiting, so nothing to add");

        assert!(store.claim_check(round.id).unwrap());
        assert!(!store.claim_check(round.id).unwrap(), "somebody has it");
        store.release_check(round.id).unwrap();
        assert!(store.claim_check(round.id).unwrap(), "the next one's turn");
        store.set_check_tab(round.id, "w9", Some("w9:t2")).unwrap();

        assert!(store.begin_check(round.id).unwrap());
        assert!(!store.begin_check(round.id).unwrap());

        let results = [result("a", true, Some("abc")), result("b", false, None)];
        assert!(store.finish_check(&round, &results, 0).unwrap());
        assert!(!store.finish_check(&round, &results, 0).unwrap());
        assert_eq!(state(&store, &item), Some(CheckState::Failed));
        let (_, recorded) = store.latest_dod_check(item.id).unwrap().expect("event");
        assert_eq!(recorded, results);
        let events = store.events_for_item(item.id).unwrap();
        assert_eq!(
            events.last().expect("event").note.as_deref(),
            Some("1/2 DoD checks passed on abc; failed: b"),
            "a run in which every check ran reads as before"
        );
        let passed = store.passed_checks(item.id, "abc").unwrap();
        assert_eq!(passed, results[..1]);
        assert!(store.passed_checks(item.id, "def").unwrap().is_empty());
    }

    #[test]
    fn a_new_report_replaces_a_run_on_an_older_commit() {
        let (mut store, board, item) = in_review();
        let old = store.request_check(board.id, &item.key, None).unwrap();
        store.set_check_tab(old.id, "w9", Some("w9:t2")).unwrap();
        store.begin_check(old.id).unwrap();
        store.set_check_commit(old.id, Some("abc")).unwrap();

        let mut request = |commit| store.request_check(board.id, &item.key, commit).unwrap().id;
        assert_eq!(request(Some("abc")), old.id, "that is being checked");
        let new = request(Some("def"));
        assert_ne!(new, old.id);

        assert!(!store.check_is_running(old.id).unwrap());
        assert!(!store.finish_check(&old, &[], 0).unwrap(), "too late");
        assert_eq!(state(&store, &item), Some(CheckState::Pending));
        let unused = store.checks_with_unused_tabs(board.id).unwrap();
        assert_eq!(unused.len(), 1);
        assert_eq!(unused[0].id, old.id);
    }

    #[test]
    fn leaving_review_ends_a_round_and_releases_its_tab() {
        let (mut store, board, item) = in_review();
        let round = store.request_check(board.id, &item.key, None).unwrap();
        store.set_check_tab(round.id, "w9", Some("w9:t2")).unwrap();
        store.begin_check(round.id).unwrap();
        let failed = [result("a", false, None)];
        store.finish_check(&round, &failed, 0).unwrap();
        assert!(store.checks_with_unused_tabs(board.id).unwrap().is_empty());

        store
            .move_item(board.id, &item.key, Status::InProgress)
            .unwrap();
        assert_eq!(state(&store, &item), None);
        assert_eq!(store.checks_with_unused_tabs(board.id).unwrap().len(), 1);
        store.clear_check_tab(round.id).unwrap();
        assert!(store.checks_with_unused_tabs(board.id).unwrap().is_empty());
        assert!(store.request_check(board.id, &item.key, None).is_err());

        store
            .move_item(board.id, &item.key, Status::Review)
            .unwrap();
        let round = store.request_check(board.id, &item.key, None).unwrap();
        store.move_item(board.id, &item.key, Status::Done).unwrap();
        assert!(!store.begin_check(round.id).unwrap(), "nobody waits for it");
        assert!(store.open_checks(board.id).unwrap().is_empty());
    }

    #[test]
    fn an_open_round_goes_along_to_review_and_a_finished_one_does_not() {
        for finished in [false, true] {
            let (mut store, board, item) = in_review();
            let go = |store: &mut Store, to| store.move_item(board.id, &item.key, to).unwrap();
            go(&mut store, Status::InProgress);
            let request = store.request_check_by_hand(board.id, &item.key, None);
            let round = request.expect("round");
            store.begin_check(round.id).unwrap();
            if finished {
                let passed = [result("a", true, Some("abc"))];
                store.finish_check(&round, &passed, 0).unwrap();
            }
            // Its agent has a question in between.
            go(&mut store, Status::Blocked);
            assert!(
                state(&store, &item).is_some(),
                "it is still about this work"
            );
            go(&mut store, Status::InProgress);
            go(&mut store, Status::Review);
            let expected = (!finished).then_some(CheckState::Running);
            assert_eq!(state(&store, &item), expected);
            assert_eq!(
                store.passed_checks(item.id, "abc").unwrap().len(),
                usize::from(finished),
                "the result is kept"
            );
        }
    }

    #[test]
    fn a_round_ends_when_the_work_on_its_item_does() {
        for to in [Status::Backlog, Status::Ready, Status::Cancelled] {
            let mut store = store();
            let board = board(&mut store);
            let sprint = store.start_sprint(board.id, "sprint-1", 7, None).unwrap();
            let item = store
                .create_item(board.id, &new_item("work", None), Some(sprint.id))
                .unwrap();
            for status in [Status::Ready, Status::InProgress] {
                store.move_item(board.id, &item.key, status).unwrap();
            }
            let request = store.request_check_by_hand(board.id, &item.key, None);
            let round = request.expect("round");
            store.begin_check(round.id).unwrap();
            // Only the end of its Sprint takes it straight there.
            if to == Status::Backlog {
                store.close_sprint(board.id).unwrap();
            } else {
                store.move_item(board.id, &item.key, to).unwrap();
            }
            assert!(!store.check_is_running(round.id).unwrap(), "{to:?}");
            assert_eq!(state(&store, &item), None, "{to:?}");
            let refused = store.request_check_by_hand(board.id, &item.key, None);
            let refused = refused.expect_err("nobody works on it").to_string();
            assert!(refused.contains("only In Progress and Review"), "{refused}");
        }
    }

    #[test]
    fn another_session_shows_a_round_and_leaves_it_alone() {
        let (mut store, board, item) = in_review();
        let round = store.request_check(board.id, &item.key, None).unwrap();
        store.set_check_tab(round.id, "w9", Some("w9:t2")).unwrap();
        run_in_another_session(&store, item.id);
        assert_eq!(up_to(&store, board.id).as_deref(), ELSEWHERE);
        let shown = &store.current_checks(board.id).unwrap()[&item.id];
        assert_eq!(shown.state, CheckState::Pending);

        store.begin_check(round.id).unwrap();
        let passed = [result("a", true, None)];
        store.finish_check(&round, &passed, 0).unwrap();
        assert!(store.checks_with_unused_tabs(board.id).unwrap().is_empty());
        let shown = &store.current_checks(board.id).unwrap()[&item.id];
        assert_eq!(shown.state, CheckState::Passed);
    }

    /// A Rework can take the item to another session while the tab is still open.
    #[test]
    fn a_tab_is_only_closed_in_the_session_that_has_it() {
        for (link, round, is_here) in whereabouts() {
            let (mut store, board, item) = in_review();
            let check = store.request_check(board.id, &item.key, None).unwrap();
            store.set_check_tab(check.id, "w9", Some("w9:t2")).unwrap();
            link_in_session(&store, item.id, link.as_deref());
            rounds_in_session(&store, item.id, round.as_deref());
            store
                .move_item(board.id, &item.key, Status::InProgress)
                .unwrap();
            let unused = store.checks_with_unused_tabs(board.id).unwrap();
            assert_eq!(!unused.is_empty(), is_here, "{link:?} {round:?}");
        }
    }

    #[test]
    fn a_check_without_a_tab_is_up_to_the_session_of_the_item() {
        let (mut store, board, item) = in_review();
        let round = store.request_check(board.id, &item.key, None).unwrap();
        assert!(store.claim_check(round.id).unwrap());
        store.set_check_tab(round.id, "w9", Some("w9:t2")).unwrap();
        // Its command could not be run there.
        store.release_check(round.id).unwrap();
        assert_eq!(up_to(&store, board.id), None);
        link_in_session(&store, item.id, ELSEWHERE);
        assert_eq!(up_to(&store, board.id).as_deref(), ELSEWHERE);
    }

    /// Two syncs can find at the same time that the process of a round is gone, whether it ran
    /// the checks or waited for its turn.
    #[test]
    fn a_stopped_round_is_only_replaced_once() {
        for began in [false, true] {
            let (mut store, board, item) = in_review();
            let stopped = store.request_check_by_hand(board.id, &item.key, None);
            let stopped = stopped.expect("round");
            assert!(!store.claim_check(stopped.id).unwrap(), "it needs no tab");
            if began {
                store.begin_check(stopped.id).unwrap();
            }
            let (_, seen, _) = store.open_checks(board.id).unwrap().remove(0);

            let again = store.request_stopped_check(&seen).unwrap();
            let again = again.expect("a new round");
            assert_ne!(again.id, stopped.id);
            assert_eq!(again.opened_at, None, "nobody has begun with it");
            // That one runs by the time the other sync gets here.
            store.begin_check(again.id).unwrap();
            assert!(store.request_stopped_check(&seen).unwrap().is_none());
            assert_eq!(store.current_check(item.id).unwrap().unwrap().id, again.id);
            assert!(store.check_is_running(again.id).unwrap());
        }
    }

    #[test]
    fn a_round_is_only_interrupted_in_the_state_it_was_seen_in() {
        let (mut store, board, item) = in_review();
        let round = store.request_check(board.id, &item.key, None).unwrap();
        store.begin_check(round.id).unwrap();
        assert!(!store.interrupt_check(&round, "never began").unwrap());

        let (_, round, _) = store.open_checks(board.id).unwrap().remove(0);
        assert!(store.interrupt_check(&round, "it was stopped").unwrap());
        assert_eq!(state(&store, &item), Some(CheckState::Cancelled));
        let events = store.events_for_item(item.id).unwrap();
        let event = events.last().expect("event");
        assert!(event.is(EventKind::DodCheckInterrupted));
        assert_eq!(event.note.as_deref(), Some("it was stopped"));
    }

    #[test]
    fn a_run_that_stopped_says_how_many_checks_did_not_run() {
        for (results, not_run, note) in [
            (
                vec![result("lint clean", false, Some("0123456789"))],
                3,
                "0/4 DoD checks passed on 0123456; failed: lint clean; not run: 3",
            ),
            (
                vec![result("lint clean", false, None)],
                3,
                "0/4 DoD checks passed; failed: lint clean; not run: 3",
            ),
            (
                vec![result("lint clean", false, Some("0123456789"))],
                0,
                "0/1 DoD checks passed on 0123456; failed: lint clean",
            ),
            (
                vec![
                    result("lint clean", true, Some("0123456789")),
                    result("tests pass", true, Some("0123456789")),
                ],
                0,
                "2/2 DoD checks passed on 0123456",
            ),
        ] {
            let (mut store, board, item) = in_review();
            let round = store.request_check(board.id, &item.key, None).unwrap();
            store.begin_check(round.id).unwrap();
            assert!(store.finish_check(&round, &results, not_run).unwrap());
            let events = store.events_for_item(item.id).unwrap();
            let event = events.last().expect("event");
            assert!(event.is(EventKind::DodChecked));
            assert_eq!(event.note.as_deref(), Some(note));
            let (_, payload) = store.latest_dod_check(item.id).unwrap().expect("event");
            assert_eq!(payload, results, "the payload holds only what ran");
        }
    }
}
