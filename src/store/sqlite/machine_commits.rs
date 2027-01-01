//! Which commits the other Machines have, so that they are sent only what they lack.

use rusqlite::params;

use super::base_branches::is_told_of_sent_base;
use super::error::StoreError;
use super::messages::Handling;
use super::{Store, now_rfc3339};
use crate::domain::NotFollowed;

impl Handling<'_> {
    /// Whether this computer is the Main Machine of the board that the Hub calls this.
    pub fn is_main_machine(&self, hub_board_id: &str) -> Result<bool, StoreError> {
        let mut stmt = self
            .0
            .prepare_cached("SELECT 1 FROM shared_board WHERE hub_board_id = ?1")?;
        Ok(stmt.exists([hub_board_id])?)
    }

    /// Record which commits a Machine has of a board, and why its branch did not follow, if it
    /// did not, instead of what it has said before.
    pub fn record_commits(
        &self,
        hub_board_id: &str,
        machine_id: &str,
        commits: &[String],
        not_followed: Option<&NotFollowed>,
    ) -> Result<(), StoreError> {
        let commits = serde_json::to_string(commits)?;
        let code = not_followed.map(|it| it.code.as_str());
        is_told_of_sent_base(&self.0, hub_board_id, machine_id, &commits, code)?;
        // A message that was refused is over once the Machine has what it was to bring.
        self.0.execute(
            "DELETE FROM outgoing_message
             WHERE refused = 1 AND id IN (
               SELECT s.message_id FROM sent_base s
               WHERE s.hub_board_id = ?1 AND s.machine_id = ?2
                 AND s.head IN (SELECT value FROM json_each(?3))
             )",
            params![hub_board_id, machine_id, &commits],
        )?;
        let not_followed = not_followed.map(serde_json::to_string).transpose()?;
        self.0.execute(
            "INSERT OR REPLACE INTO machine_commits
               (hub_board_id, machine_id, commits, not_followed, at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                hub_board_id,
                machine_id,
                commits,
                not_followed,
                now_rfc3339()
            ],
        )?;
        Ok(())
    }
}

impl Store {
    /// The commits that a Machine has of a board, as far as it has said so: first the one that
    /// its Base Branch is at. Empty if it has not said anything.
    pub fn commits_of_machine(
        &self,
        hub_board_id: &str,
        machine_id: &str,
    ) -> Result<Vec<String>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT commits FROM machine_commits WHERE hub_board_id = ?1 AND machine_id = ?2",
        )?;
        let mut rows = stmt.query([hub_board_id, machine_id])?;
        let Some(row) = rows.next()? else {
            return Ok(Vec::new());
        };
        let commits: String = row.get(0)?;
        Ok(serde_json::from_str(&commits)?)
    }
}
