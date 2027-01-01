//! How the Base Branch of a Shared Board gets to the Machines that have joined it: what the
//! Main Machine has sent to each, and what has become of that here.

use jiff::{SignedDuration, Timestamp};
use rusqlite::{Connection, OptionalExtension, Row, params};

use super::error::StoreError;
use super::messages::{Handling, send_in_tx};
use super::{Store, now_rfc3339, parse_rfc3339, rfc3339};
use crate::domain::{MachineCommits, NewMessage, NotFollowed, ReceivedBase, SentBase};

/// The commits in a column that has them as a JSON array.
fn commits(row: &Row<'_>, column: &str) -> rusqlite::Result<Option<Vec<String>>> {
    let text: Option<String> = row.get(column)?;
    // Without them, everything is sent once more.
    Ok(text.and_then(|text| serde_json::from_str(&text).ok()))
}

/// The `not_followed` in a column that has it as JSON.
fn not_followed(row: &Row<'_>, column: &str) -> rusqlite::Result<Option<NotFollowed>> {
    let text: Option<String> = row.get(column)?;
    Ok(text.and_then(|text| serde_json::from_str(&text).ok()))
}

fn map_sent(row: &Row<'_>) -> rusqlite::Result<SentBase> {
    let at: String = row.get("sent_at")?;
    Ok(SentBase {
        branch: row.get("branch")?,
        commit: row.get("head")?,
        message: row.get("message_id")?,
        built_on: commits(row, "built_on")?.unwrap_or_default(),
        at: parse_rfc3339(&at),
        is_unsure: row.get("unsure")?,
    })
}

fn map_received(row: &Row<'_>) -> rusqlite::Result<ReceivedBase> {
    Ok(ReceivedBase {
        branch: row.get("branch")?,
        commit: row.get("head")?,
        file: row.get("file")?,
        message: row.get("message_id")?,
        told: commits(row, "told")?,
        told_not_followed: not_followed(row, "told_not_followed")?,
        problem: row.get("problem")?,
    })
}

/// Take down whether a Machine that says it has these `commits`, a JSON array, has got what
/// was sent to it last. `not_followed` is the code that it says its branch did not follow for,
/// if any: then it lacks commits whenever that is `not_arrived`.
pub(super) fn is_told_of_sent_base(
    conn: &Connection,
    hub_board_id: &str,
    machine_id: &str,
    commits: &str,
    not_followed: Option<&str>,
) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE sent_base SET unsure = (head NOT IN (SELECT value FROM json_each(?3))
             OR COALESCE(?4, '') = 'not_arrived')
         WHERE hub_board_id = ?1 AND machine_id = ?2",
        params![hub_board_id, machine_id, commits, not_followed],
    )?;
    Ok(())
}

impl Handling<'_> {
    /// Whether this computer has joined that board of this Machine.
    pub fn has_joined(
        &self,
        hub_board_id: &str,
        main_machine_id: &str,
    ) -> Result<bool, StoreError> {
        let mut stmt = self.0.prepare_cached(
            "SELECT 1 FROM joined_board WHERE hub_board_id = ?1 AND main_machine_id = ?2",
        )?;
        Ok(stmt.exists([hub_board_id, main_machine_id])?)
    }

    /// Record where the Base Branch of a joined board is on its Main Machine, so that the one
    /// here follows. That replaces what is not done yet of an earlier message.
    pub fn record_received_base(
        &self,
        hub_board_id: &str,
        base: &ReceivedBase,
    ) -> Result<(), StoreError> {
        self.0.execute(
            "INSERT OR REPLACE INTO received_base
               (hub_board_id, branch, head, file, message_id, try_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                hub_board_id,
                base.branch,
                base.commit,
                base.file,
                base.message,
                now_rfc3339(),
            ],
        )?;
        Ok(())
    }
}

/// On the Main Machine.
impl Store {
    /// The Machines that have told which commits of a board they have, with these commits and
    /// why their branch did not follow, if it did not.
    pub fn commits_of_machines(
        &self,
        hub_board_id: &str,
    ) -> Result<Vec<MachineCommits>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT machine_id, commits, not_followed FROM machine_commits
             WHERE hub_board_id = ?1 ORDER BY machine_id",
        )?;
        let machines = stmt.query_map([hub_board_id], |row| {
            Ok(MachineCommits {
                machine_id: row.get(0)?,
                commits: commits(row, "commits")?.unwrap_or_default(),
                not_followed: not_followed(row, "not_followed")?,
            })
        })?;
        Ok(machines.collect::<rusqlite::Result<_>>()?)
    }

    /// Record that these are the other Machines that have joined a board, and forget what is known
    /// about the commits of any that has left it.
    pub fn keep_machines(
        &mut self,
        hub_board_id: &str,
        machine_ids: &[String],
    ) -> Result<(), StoreError> {
        self.record_joined(hub_board_id, machine_ids)?;
        let known = self.commits_of_machines(hub_board_id)?;
        if known.iter().all(|it| machine_ids.contains(&it.machine_id)) {
            return Ok(());
        }
        let machine_ids = serde_json::to_string(machine_ids)?;
        let tx = self.write_tx()?;
        for table in ["machine_commits", "sent_base"] {
            let delete = format!(
                "DELETE FROM {table} WHERE hub_board_id = ?1
                   AND machine_id NOT IN (SELECT value FROM json_each(?2))"
            );
            tx.execute(&delete, [hub_board_id, &machine_ids])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// What was sent last to a Machine about the Base Branch of a board.
    pub fn sent_base(
        &self,
        hub_board_id: &str,
        machine_id: &str,
    ) -> Result<Option<SentBase>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT * FROM sent_base WHERE hub_board_id = ?1 AND machine_id = ?2",
        )?;
        let sent = stmt.query_row([hub_board_id, machine_id], map_sent);
        Ok(sent.optional()?)
    }

    /// Record that the message with this id may have no effect any more.
    pub fn doubt_sent_base(&mut self, message_id: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE sent_base SET unsure = 1 WHERE message_id = ?1",
            [message_id],
        )?;
        Ok(())
    }

    /// Record that the message with this id is on its way as if it had just been sent.
    pub fn trust_sent_base(&mut self, message_id: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE sent_base SET unsure = 0, sent_at = ?2 WHERE message_id = ?1",
            params![message_id, now_rfc3339()],
        )?;
        Ok(())
    }

    /// Write a message that says where `branch` is, in place of the last one to the same
    /// Machine, which has said that it has the commits `built_on`. Returns its id.
    pub fn send_base(
        &mut self,
        message: &NewMessage<'_>,
        branch: &str,
        commit: &str,
        built_on: &[String],
    ) -> Result<String, StoreError> {
        let tx = self.write_tx()?;
        // The Hub may not have got that one yet.
        tx.execute(
            "DELETE FROM outgoing_message WHERE id IN
               (SELECT message_id FROM sent_base WHERE hub_board_id = ?1 AND machine_id = ?2)",
            [message.board, message.to],
        )?;
        let id = send_in_tx(&tx, message)?;
        tx.execute(
            "INSERT OR REPLACE INTO sent_base
               (hub_board_id, machine_id, branch, head, message_id, built_on, sent_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                message.board,
                message.to,
                branch,
                commit,
                id,
                serde_json::to_string(built_on)?,
                now_rfc3339(),
            ],
        )?;
        tx.commit()?;
        Ok(id)
    }

    /// Why the last message about the Base Branch to `machine_id` was refused, if it was.
    pub fn refused_base_problem(
        &self,
        hub_board_id: &str,
        machine_id: &str,
    ) -> Result<Option<String>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT o.problem FROM sent_base s
             JOIN outgoing_message o ON o.id = s.message_id
             WHERE s.hub_board_id = ?1 AND s.machine_id = ?2 AND o.refused = 1",
        )?;
        Ok(stmt
            .query_row([hub_board_id, machine_id], |row| row.get(0))
            .optional()?)
    }
}

/// On a Machine that has joined the board.
impl Store {
    pub fn received_base(&self, hub_board_id: &str) -> Result<Option<ReceivedBase>, StoreError> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT * FROM received_base WHERE hub_board_id = ?1")?;
        Ok(stmt.query_row([hub_board_id], map_received).optional()?)
    }

    /// The slugs of the joined boards whose Base Branch is to follow `now`. Nobody else gets
    /// them again before `again_after`.
    pub fn claim_bases_to_follow(
        &mut self,
        now: Timestamp,
        again_after: SignedDuration,
    ) -> Result<Vec<String>, StoreError> {
        let due = "SELECT j.slug, r.hub_board_id FROM received_base r
                   JOIN joined_board j ON j.hub_board_id = r.hub_board_id
                   WHERE r.try_at <= ?1 ORDER BY j.slug";
        let now_text = rfc3339(now);
        // Most of the time there is nothing to write.
        if !self.conn.prepare_cached(due)?.exists([&now_text])? {
            return Ok(Vec::new());
        }
        let tx = self.write_tx()?;
        let claimed = tx
            .prepare_cached(due)?
            .query_map([&now_text], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<Vec<(String, String)>>>()?;
        let again_at = rfc3339(now + again_after);
        for (_, hub_board_id) in &claimed {
            tx.execute(
                "UPDATE received_base SET try_at = ?2 WHERE hub_board_id = ?1",
                [hub_board_id, &again_at],
            )?;
        }
        tx.commit()?;
        Ok(claimed.into_iter().map(|(slug, _)| slug).collect())
    }

    /// Record what has become of the message `base` here, which the Main Machine was then told
    /// with the commits in it and why the branch did not follow. The next attempt is at
    /// `try_at`; `None` if none is needed. `false` if another message has replaced it meanwhile.
    pub fn record_followed_base(
        &mut self,
        base: &ReceivedBase,
        try_at: Option<Timestamp>,
    ) -> Result<bool, StoreError> {
        let told = base.told.as_ref().map(serde_json::to_string).transpose()?;
        let not_followed = base
            .told_not_followed
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let recorded = self.conn.execute(
            "UPDATE received_base
             SET try_at = ?2, told = ?3, told_not_followed = ?4, problem = ?5
             WHERE message_id = ?1",
            params![
                base.message,
                try_at.map(rfc3339),
                told,
                not_followed,
                base.problem
            ],
        )?;
        Ok(recorded > 0)
    }

    /// Record what this computer has told the Main Machine about the newest `base`, without
    /// changing what becomes of the branch itself. `false` if another message has replaced it
    /// meanwhile.
    pub fn record_told_base(&mut self, base: &ReceivedBase) -> Result<bool, StoreError> {
        let told = base.told.as_ref().map(serde_json::to_string).transpose()?;
        let not_followed = base
            .told_not_followed
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let recorded = self.conn.execute(
            "UPDATE received_base SET told = ?2, told_not_followed = ?3 WHERE message_id = ?1",
            params![base.message, told, not_followed],
        )?;
        Ok(recorded > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::path::Path;

    use serde_json::json;

    use super::super::joined_boards::NewJoin;
    use crate::store::sqlite::test_support::*;

    fn message<'a>(to: &'a str) -> NewMessage<'a> {
        NewMessage {
            board: "b_1",
            to,
            kind: "base",
            payload: json!({ "format": 1 }),
            file: None,
        }
    }

    fn has(store: &mut Store, machine: &str, commits: &[&str]) {
        let commits: Vec<String> = commits.iter().map(ToString::to_string).collect();
        let handling = Handling(store.write_tx().expect("a transaction"));
        let recorded = handling.record_commits("b_1", machine, &commits, None);
        recorded.expect("record");
        handling.0.commit().expect("commit");
    }

    fn sent(store: &Store, machine: &str) -> Option<SentBase> {
        store.sent_base("b_1", machine).expect("read")
    }

    fn has_with(
        store: &mut Store,
        machine: &str,
        commits: &[&str],
        not_followed: Option<&NotFollowed>,
    ) {
        let commits: Vec<String> = commits.iter().map(ToString::to_string).collect();
        let handling = Handling(store.write_tx().expect("a transaction"));
        let recorded = handling.record_commits("b_1", machine, &commits, not_followed);
        recorded.expect("record");
        handling.0.commit().expect("commit");
    }

    #[test]
    fn what_a_machine_says_about_not_following_is_kept_until_its_next_has() {
        let mut store = store();
        let reason = NotFollowed {
            branch: "main".to_string(),
            code: "uncommitted_changes".to_string(),
            reason: "/code/shop has uncommitted changes".to_string(),
        };
        has_with(&mut store, "m_mini", &["c1"], Some(&reason));
        assert_eq!(
            store.commits_of_machines("b_1").expect("list"),
            [MachineCommits {
                machine_id: "m_mini".to_string(),
                commits: vec!["c1".to_string()],
                not_followed: Some(reason.clone()),
            }]
        );
        // Its next `has` without one takes it away again.
        has_with(&mut store, "m_mini", &["c1"], None);
        assert_eq!(
            store.commits_of_machines("b_1").expect("list"),
            [MachineCommits {
                machine_id: "m_mini".to_string(),
                commits: vec!["c1".to_string()],
                not_followed: None,
            }]
        );
    }

    #[test]
    fn a_base_that_has_not_arrived_is_sent_again_even_if_its_head_is_named() {
        let mut store = store();
        let to_mini = message("m_mini");
        let built_on = ["c1".to_string()];
        store
            .send_base(&to_mini, "main", "c2", &built_on)
            .expect("write");
        assert!(!sent(&store, "m_mini").expect("sent").is_unsure);
        let reason = NotFollowed {
            branch: "main".to_string(),
            code: "not_arrived".to_string(),
            reason: "this repository lacks c0".to_string(),
        };
        has_with(&mut store, "m_mini", &["c2", "c1"], Some(&reason));
        assert!(sent(&store, "m_mini").expect("sent").is_unsure);
    }

    #[test]
    fn what_a_machine_says_shows_whether_it_has_got_the_last_message() {
        let mut store = store();
        has(&mut store, "m_mini", &["c1"]);
        assert_eq!(sent(&store, "m_mini"), None);
        let built_on = ["c1".to_string()];
        let to_mini = message("m_mini");
        let written = store.send_base(&to_mini, "main", "c2", &built_on);
        written.expect("write");
        let first = sent(&store, "m_mini").expect("sent");
        assert_eq!((&*first.branch, &*first.commit), ("main", "c2"));
        assert_eq!(
            (&first.built_on[..], first.is_unsure),
            (&built_on[..], false)
        );

        has(&mut store, "m_air", &["c1"]);
        assert!(!sent(&store, "m_mini").expect("sent").is_unsure);
        has(&mut store, "m_mini", &["c1"]);
        assert!(sent(&store, "m_mini").expect("sent").is_unsure);
        has(&mut store, "m_mini", &["mine", "c2", "c1"]);
        assert!(!sent(&store, "m_mini").expect("sent").is_unsure);
        store.doubt_sent_base(&first.message).expect("doubt");
        assert!(sent(&store, "m_mini").expect("sent").is_unsure);
        store.trust_sent_base(&first.message).expect("trust");
        assert!(!sent(&store, "m_mini").expect("sent").is_unsure);

        // Only the last one waits to be sent.
        let written = store.send_base(&to_mini, "main", "c3", &built_on);
        written.expect("write");
        let written = store.send_base(&message("m_air"), "main", "c3", &built_on);
        written.expect("write");
        let waiting = store.outgoing_messages().expect("list");
        let waiting: Vec<&str> = waiting.iter().map(|message| &*message.id).collect();
        let last = ["m_mini", "m_air"].map(|to| sent(&store, to).expect("sent").message);
        assert_eq!(waiting, last);

        // `mini` has left the board.
        store
            .keep_machines("b_1", &["m_air".to_string(), "m_new".to_string()])
            .expect("clean up");
        assert_eq!(sent(&store, "m_mini"), None);
        assert!(sent(&store, "m_air").is_some());
        let told = store.commits_of_machines("b_1").expect("list");
        assert_eq!(
            told,
            [MachineCommits {
                machine_id: "m_air".to_string(),
                commits: vec!["c1".to_string()],
                not_followed: None,
            }]
        );
    }

    #[test]
    fn a_branch_is_followed_by_one_at_a_time_until_it_is_there() {
        let mut store = store();
        let joins = NewJoin {
            hub_id: "b_1",
            slug: "shop",
            name: "Shop",
            main_machine_id: "m_mac",
            main_machine: "mac",
        };
        store
            .join_board(None, Path::new("/code/shop"), joins)
            .expect("join");
        let received = |message: &str| ReceivedBase {
            branch: "main".to_string(),
            commit: "c1".to_string(),
            file: None,
            message: message.to_string(),
            told: None,
            told_not_followed: None,
            problem: None,
        };
        let receive = |store: &mut Store, base: &ReceivedBase| {
            let handling = Handling(store.write_tx().expect("a transaction"));
            assert!(handling.has_joined("b_1", "m_mac").expect("read"));
            assert!(!handling.has_joined("b_1", "m_air").expect("read"));
            let recorded = handling.record_received_base("b_1", base);
            recorded.expect("record");
            handling.0.commit().expect("commit");
        };
        let now = Timestamp::now();
        let minute = SignedDuration::from_mins(1);
        let claim = |store: &mut Store, at| store.claim_bases_to_follow(at, minute).expect("claim");
        assert_eq!(claim(&mut store, now), [""; 0]);

        let mut first = received("1");
        receive(&mut store, &first);
        assert_eq!(claim(&mut store, now), ["shop"]);
        assert_eq!(claim(&mut store, now), [""; 0], "somebody is at it");
        assert_eq!(claim(&mut store, now + minute), ["shop"], "it was killed");

        first.told = Some(vec!["c0".to_string()]);
        first.problem = Some("no space left".to_string());
        assert!(
            store
                .record_followed_base(&first, Some(now))
                .expect("record")
        );
        assert_eq!(
            store.received_base("b_1").expect("read"),
            Some(first.clone())
        );
        assert_eq!(claim(&mut store, now), ["shop"]);

        // Nothing that is left to do about the first one counts any more.
        let mut second = received("2");
        receive(&mut store, &second);
        assert!(!store.record_followed_base(&first, None).expect("record"));
        assert_eq!(
            store.received_base("b_1").expect("read"),
            Some(second.clone())
        );
        assert_eq!(claim(&mut store, now), ["shop"]);
        second.told = Some(vec!["c1".to_string()]);
        assert!(store.record_followed_base(&second, None).expect("record"));
        assert_eq!(claim(&mut store, now + minute * 60), [""; 0]);

        store
            .leave_board(store.joined_boards().unwrap()[0].board_id)
            .expect("leave");
        assert_eq!(store.received_base("b_1").expect("read"), None);
    }
}
