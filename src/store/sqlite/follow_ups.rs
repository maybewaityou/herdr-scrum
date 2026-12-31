//! Follow-ups: what agents left on an item for later, and what the human decided.

use rusqlite::{Connection, Params, Row, params};

use super::error::StoreError;
use super::sprint_plan::insert_plan_items;
use super::{Store, clean_text, now_rfc3339};
use crate::domain::{FollowUp, FollowUpSource, FollowUpState, Item, NewItem, same_text};

fn map_follow_up(row: &Row<'_>) -> rusqlite::Result<FollowUp> {
    let source: String = row.get("source")?;
    let state: String = row.get("state")?;
    Ok(FollowUp {
        id: row.get("id")?,
        item: row.get("item_key")?,
        item_title: row.get("item_title")?,
        text: row.get("text")?,
        source: FollowUpSource::parse(&source).unwrap_or(FollowUpSource::Developer),
        agent: row.get("agent")?,
        created_at: row.get("created_at")?,
        state: FollowUpState::parse(&state).unwrap_or(FollowUpState::Open),
        filed_as: row.get("filed_key")?,
        settled_at: row.get("settled_at")?,
    })
}

/// The Follow-ups `f` on items `i` that meet `condition`, oldest first.
fn query_follow_ups(
    conn: &Connection,
    condition: &str,
    params: impl Params,
) -> Result<Vec<FollowUp>, StoreError> {
    let mut stmt = conn.prepare(&format!(
        "SELECT f.id, i.key AS item_key, i.title AS item_title, f.text, f.source, f.agent,
                f.created_at, f.state, filed.key AS filed_key, f.settled_at
         FROM follow_up f
         JOIN item i ON i.id = f.item_id
         LEFT JOIN item filed ON filed.id = f.filed_id
         WHERE {condition}
         ORDER BY f.id"
    ))?;
    let rows = stmt.query_map(params, map_follow_up)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn query_follow_up(conn: &Connection, board_id: i64, id: i64) -> Result<FollowUp, StoreError> {
    let found = query_follow_ups(conn, "i.board_id = ?1 AND f.id = ?2", [board_id, id])?;
    let found = found.into_iter().next();
    found.ok_or(StoreError::FollowUpNotFound(id))
}

/// Refuse to decide about a Follow-up again that has become an item.
fn guard_not_filed(follow_up: &FollowUp) -> Result<(), StoreError> {
    match &follow_up.filed_as {
        Some(key) => Err(StoreError::FollowUpFiled {
            id: follow_up.id,
            key: key.clone(),
        }),
        None => Ok(()),
    }
}

/// Record what an agent left for later on an item.
///
/// Texts without a word are left out, and so is what the item has already, whatever became
/// of it: after a Rework, an agent often reports the same limitation again.
pub(super) fn record_follow_ups(
    tx: &rusqlite::Transaction<'_>,
    item_id: i64,
    source: FollowUpSource,
    agent: Option<&str>,
    texts: &[String],
) -> Result<(), StoreError> {
    let known = query_follow_ups(tx, "f.item_id = ?1", [item_id])?;
    let mut known: Vec<String> = known.into_iter().map(|it| it.text).collect();
    for text in texts {
        let Some(text) = clean_text(Some(text)) else {
            continue;
        };
        if known.iter().any(|it| same_text(it, &text)) {
            continue;
        }
        tx.execute(
            "INSERT INTO follow_up (item_id, text, source, agent, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![item_id, text, source.as_str(), agent, now_rfc3339()],
        )?;
        known.push(text);
    }
    Ok(())
}

impl Store {
    /// Every Follow-up on the board, oldest first.
    pub fn follow_ups(&self, board_id: i64) -> Result<Vec<FollowUp>, StoreError> {
        query_follow_ups(&self.conn, "i.board_id = ?1", [board_id])
    }

    /// The Follow-ups that were found on an item, oldest first.
    pub fn follow_ups_of_item(&self, item_id: i64) -> Result<Vec<FollowUp>, StoreError> {
        query_follow_ups(&self.conn, "f.item_id = ?1", [item_id])
    }

    /// The Follow-up that an item was made of, if it was.
    pub fn origin_of_item(&self, item_id: i64) -> Result<Option<FollowUp>, StoreError> {
        let found = query_follow_ups(&self.conn, "f.filed_id = ?1", [item_id])?;
        Ok(found.into_iter().next())
    }

    pub fn follow_up(&self, board_id: i64, id: i64) -> Result<FollowUp, StoreError> {
        query_follow_up(&self.conn, board_id, id)
    }

    /// Put a Follow-up into the Product Backlog as `new`.
    ///
    /// This works once, however many processes try. One that was dismissed can still be
    /// filed, so that a wrong key press loses nothing.
    pub fn file_follow_up(
        &mut self,
        board_id: i64,
        id: i64,
        new: &NewItem,
    ) -> Result<Item, StoreError> {
        new.validate()?;
        let tx = self.write_tx()?;
        guard_not_filed(&query_follow_up(&tx, board_id, id)?)?;

        let now = now_rfc3339();
        let keys = insert_plan_items(&tx, board_id, None, std::slice::from_ref(new), &now)?;
        let key = keys.into_iter().next().unwrap_or_default();
        tx.execute(
            "UPDATE follow_up
             SET state = 'filed', settled_at = ?1,
                 filed_id = (SELECT id FROM item WHERE board_id = ?2 AND key = ?3)
             WHERE id = ?4",
            params![now, board_id, key, id],
        )?;
        tx.commit()?;
        self.get_item(board_id, &key)?
            .ok_or(StoreError::ItemNotFound(key))
    }

    /// Record that nothing will be done about a Follow-up.
    pub fn dismiss_follow_up(&mut self, board_id: i64, id: i64) -> Result<FollowUp, StoreError> {
        let tx = self.write_tx()?;
        guard_not_filed(&query_follow_up(&tx, board_id, id)?)?;
        tx.execute(
            "UPDATE follow_up SET state = 'dismissed', settled_at = ?1
             WHERE id = ?2 AND state = 'open'",
            params![now_rfc3339(), id],
        )?;
        tx.commit()?;
        self.follow_up(board_id, id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{ReviewVerdict, ReworkBy, Status};
    use crate::store::migrations;
    use crate::store::sqlite::test_support::*;
    use crate::store::{EntryVerdicts, NewReport, NewRework};

    fn texts(texts: &[&str]) -> Vec<String> {
        texts.iter().map(|text| text.to_string()).collect()
    }

    /// Report `key` as finished from the pane `caller`, and leave `follow_ups`.
    fn report(store: &mut Store, key: &str, follow_ups: &[&str], caller: Option<&str>) {
        let board = board(store);
        let follow_ups = texts(follow_ups);
        let report = NewReport {
            summary: "done",
            follow_ups: &follow_ups,
        };
        store
            .report_completion(board.id, key, report, caller)
            .expect("report");
    }

    fn approve(store: &mut Store, key: &str, follow_ups: &[&str]) -> Vec<FollowUp> {
        let board = board(store);
        start_test_review(store, board.id, key);
        let follow_ups = texts(follow_ups);
        let entries = EntryVerdicts {
            follow_ups: &follow_ups,
            ..EntryVerdicts::default()
        };
        let verdict = ReviewVerdict::Approved;
        store
            .finish_review(board.id, key, verdict, None, "secret-token", false, entries)
            .expect("approve")
            .follow_ups
    }

    fn started(store: &mut Store, title: &str) -> Item {
        let board = board(store);
        let item = store
            .create_item(board.id, &new_item(title, None), None)
            .expect("item");
        store
            .move_item(board.id, &item.key, Status::Ready)
            .expect("ready");
        store
            .start_item_link(board.id, &item.key, "w9", "w9:p1", None, "scrum-s-1")
            .expect("start");
        item
    }

    #[test]
    fn a_report_and_an_approval_leave_follow_ups_with_their_authors() {
        let mut store = store();
        let item = started(&mut store, "upload");
        let left = ["no limit", "  ", "slow for large files\nabove 1 GB"];
        report(&mut store, &item.key, &left, Some("w9:p1"));

        let found = approve(&mut store, &item.key, &["No  limit ", "rename the flag"]);

        // What is there already does not come again, and neither does an empty text.
        let found = found.iter().map(|it| {
            let agent = it.agent.as_deref().unwrap_or("-");
            (it.text.as_str(), it.source, agent, it.state)
        });
        let open = FollowUpState::Open;
        assert_eq!(
            found.collect::<Vec<_>>(),
            [
                ("no limit", FollowUpSource::Developer, "scrum-s-1", open),
                (
                    "slow for large files\nabove 1 GB",
                    FollowUpSource::Developer,
                    "scrum-s-1",
                    open
                ),
                (
                    "rename the flag",
                    FollowUpSource::Reviewer,
                    "review-s-1",
                    open
                ),
            ]
        );
        let board = board(&mut store);
        assert_eq!(store.follow_ups(board.id).unwrap().len(), 3);
        // The history says what it said before there were any.
        let events = store.events_for_item(item.id).unwrap();
        assert!(events.iter().all(|event| !event.kind.contains("follow")));
    }

    #[test]
    fn a_report_without_the_agent_does_not_name_it() {
        let mut store = store();
        let item = started(&mut store, "upload");
        report(&mut store, &item.key, &["no limit"], None);
        let found = store.follow_ups_of_item(item.id).unwrap();
        assert_eq!((found.len(), &found[0].agent), (1, &None));
    }

    #[test]
    fn a_report_that_is_refused_leaves_nothing() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("upload", None), None)
            .expect("item");
        let follow_ups = texts(&["no limit"]);
        let report = NewReport {
            summary: "done",
            follow_ups: &follow_ups,
        };
        store
            .report_completion(board.id, &item.key, report, None)
            .expect_err("it is still in the Backlog");
        assert_eq!(store.follow_ups(board.id).unwrap(), []);
    }

    #[test]
    fn what_was_dismissed_does_not_come_back_after_a_rework() {
        let mut store = store();
        let board = board(&mut store);
        let item = started(&mut store, "upload");
        report(&mut store, &item.key, &["no limit"], Some("w9:p1"));
        let id = store.follow_ups(board.id).unwrap()[0].id;
        let dismissed = store.dismiss_follow_up(board.id, id).expect("dismiss");
        assert_eq!(dismissed.state, FollowUpState::Dismissed);
        assert!(dismissed.settled_at.is_some());
        let rework = NewRework {
            by: ReworkBy::Human,
            reason: "no tests",
            commit: None,
            unmerged_base: None,
            kind: None,
            agent_kind: None,
        };
        store
            .rework_item(board.id, &item.key, rework, None)
            .expect("rework");

        report(&mut store, &item.key, &["no limit"], Some("w9:p1"));
        assert_eq!(store.follow_ups(board.id).unwrap(), [dismissed]);
    }

    #[test]
    fn a_follow_up_becomes_an_item_only_once() {
        let mut store = store();
        let board = board(&mut store);
        let item = started(&mut store, "upload");
        report(&mut store, &item.key, &["no limit", "slow"], Some("w9:p1"));
        let ids: Vec<i64> = store
            .follow_ups(board.id)
            .unwrap()
            .iter()
            .map(|it| it.id)
            .collect();

        let new = new_item("limit the retries", None);
        let filed = store.file_follow_up(board.id, ids[0], &new).expect("file");
        assert_eq!((filed.status, filed.sprint_id), (Status::Backlog, None));
        let again = store.file_follow_up(board.id, ids[0], &new).unwrap_err();
        assert_eq!(
            again.to_string(),
            format!("follow-up #{} is already filed as S-2", ids[0])
        );
        store.dismiss_follow_up(board.id, ids[0]).unwrap_err();
        assert!(store.get_item(board.id, "S-3").unwrap().is_none());

        // Both sides know about each other.
        let origin = store.origin_of_item(filed.id).unwrap().expect("origin");
        assert_eq!((origin.id, origin.item.as_str()), (ids[0], "S-1"));
        assert_eq!(origin.filed_as.as_deref(), Some("S-2"));
        assert_eq!(store.origin_of_item(item.id).unwrap(), None);

        // A wrong key press can be put right.
        let dismissed = store.dismiss_follow_up(board.id, ids[1]).unwrap();
        assert_eq!(
            store.dismiss_follow_up(board.id, ids[1]).unwrap(),
            dismissed
        );
        let filed = store.file_follow_up(board.id, ids[1], &new).expect("file");
        assert_eq!(filed.key, "S-3");
        let states = store.follow_ups(board.id).unwrap();
        assert!(states.iter().all(|it| it.state == FollowUpState::Filed));
    }

    #[test]
    fn another_board_cannot_decide_about_a_follow_up() {
        let mut store = store();
        let item = started(&mut store, "upload");
        report(&mut store, &item.key, &["no limit"], Some("w9:p1"));
        let other = store.get_or_create_board("other", "Other", None).unwrap();
        let id = store.follow_ups_of_item(item.id).unwrap()[0].id;

        assert_eq!(store.follow_ups(other.id).unwrap(), []);
        let new = new_item("limit the retries", None);
        for error in [
            store.dismiss_follow_up(other.id, id).unwrap_err(),
            store.file_follow_up(other.id, id, &new).unwrap_err(),
        ] {
            assert!(matches!(error, StoreError::FollowUpNotFound(it) if it == id));
        }
        assert!(store.follow_ups_of_item(item.id).unwrap()[0].is_open());
    }

    #[test]
    fn a_database_from_before_v31_has_no_follow_ups_and_takes_new_ones() {
        let mut store = store();
        let item = started(&mut store, "upload");
        store
            .conn
            .execute_batch("DROP TABLE follow_up; PRAGMA user_version = 30;")
            .expect("downgrade");

        migrations::migrate(&store.conn).expect("migrate");

        assert_eq!(store.follow_ups_of_item(item.id).unwrap(), []);
        report(&mut store, &item.key, &["no limit"], Some("w9:p1"));
        assert_eq!(store.follow_ups_of_item(item.id).unwrap().len(), 1);
    }
}
