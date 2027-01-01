//! What the copies of a Shared Board say about the choice of the Start Queue on its Main Machine.

use rusqlite::OptionalExtension;
use rusqlite::params;

use super::Store;
use super::error::StoreError;
use crate::domain::QueuedStart;

impl Store {
    /// Have the next copy of the board say what the queue chose for each entry, as the settings
    /// of this computer and its Machines saw it. Nothing is written unless that has changed.
    pub fn show_queue_choices(
        &mut self,
        queue: &[(String, QueuedStart)],
    ) -> Result<(), StoreError> {
        let desired = queue.iter().map(|(_, queued)| {
            let chosen = queued.choice.as_ref();
            (
                queued.id,
                (
                    i64::from(chosen.is_some()),
                    chosen.and_then(|choice| choice.now.clone()),
                    chosen.and_then(|choice| choice.waits_for.map(|lack| lack.as_str())),
                ),
            )
        });
        let mut changes = Vec::new();
        for (id, wanted) in desired {
            let current = self
                .conn
                .query_row(
                    "SELECT shown_choice, shown_now, shown_waits_for FROM queued_start
                     WHERE id = ?1",
                    [id],
                    |row| {
                        Ok((
                            row.get::<_, Option<i64>>(0)?,
                            row.get::<_, Option<String>>(1)?,
                            row.get::<_, Option<String>>(2)?,
                        ))
                    },
                )
                .optional()?;
            let wanted = (Some(wanted.0), wanted.1, wanted.2.map(str::to_string));
            if current != Some(wanted.clone()) {
                changes.push((id, wanted));
            }
        }
        if changes.is_empty() {
            return Ok(());
        }
        let tx = self.write_tx()?;
        for (id, (choice, now, waits_for)) in changes {
            tx.execute(
                "UPDATE queued_start
                 SET shown_choice = ?2, shown_now = ?3, shown_waits_for = ?4
                 WHERE id = ?1",
                params![id, choice, now, waits_for],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}
