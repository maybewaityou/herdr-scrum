//! What this computer has told the Main Machines of the boards that it has joined about being away,
//! and what is left here of the items that they have given to it.
//!
//! The last statement about each board counts. The Main Machine answers only if it is too old to
//! know what it means. Otherwise it takes the items back, which is what this computer hears.

use jiff::Timestamp;
use rusqlite::{OptionalExtension, Row, params};

use super::dispatches::map_received;
use super::error::StoreError;
use super::joined_boards::map_joined_board;
use super::messages::{Handling, send_in_tx, time};
use super::sent_progress::LAST_IS_WANTED;
use super::take_back::UNSETTLED;
use super::{Store, now_rfc3339};
use crate::domain::dispatch::ReceivedDispatch;
use crate::domain::{AWAY, AwayPayload, JoinedBoard, MESSAGE_FORMAT, NewMessage};

/// What has become of a message that says that this computer is away, or back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Told {
    /// The Hub does not have it yet.
    NotYet,
    /// The Hub has it, and the Main Machine gets it as soon as that is online.
    Sent,
    /// The Hub will never take it, for this reason. Usually the board is not shared any more.
    Refused(String),
    /// The Main Machine is too old to know what it means.
    NotUnderstood,
}

/// What this computer has last told the Main Machine of a board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaidAway {
    pub board: JoinedBoard,
    pub away: bool,
    pub at: Timestamp,
    pub told: Told,
}

fn map_said_away(row: &Row<'_>) -> rusqlite::Result<SaidAway> {
    let refused: Option<bool> = row.get("refused")?;
    let told = if row.get("is_not_understood")? {
        Told::NotUnderstood
    } else {
        match refused {
            None => Told::Sent,
            Some(false) => Told::NotYet,
            Some(true) => {
                Told::Refused(row.get::<_, Option<String>>("problem")?.unwrap_or_default())
            }
        }
    };
    Ok(SaidAway {
        board: map_joined_board(row)?,
        away: row.get("away")?,
        at: time(row, "at")?.unwrap_or_default(),
        told,
    })
}

/// An item that the Main Machine of a joined board has given to this computer, and what there is
/// still to be done here before nobody needs this computer for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemHere {
    pub received: ReceivedDispatch,
    pub board: JoinedBoard,
    /// The item was taken back, but its agent is still to be stopped here, or what that has done
    /// last is still to be written down for the Main Machine.
    pub is_ending: bool,
    /// The Hub does not have everything yet that the Main Machine is to hear about it.
    pub is_unsent: bool,
    /// What went wrong when that was last sent.
    pub send_problem: Option<String>,
    /// The Hub has got the last message about how far the work has come. `true` as well if there
    /// was nothing to tell, or if a Completion Report has taken its place.
    pub has_newest: bool,
    /// From when the newest is that the Hub has got. `None` if it has got none.
    pub sent_as_of: Option<Timestamp>,
}

fn map_item_here(row: &Row<'_>) -> Result<ItemHere, StoreError> {
    Ok(ItemHere {
        received: map_received(row)?,
        board: JoinedBoard {
            board_id: row.get("board_id")?,
            hub_id: row.get("hub_board_id")?,
            slug: row.get("board_slug")?,
            main_machine_id: row.get("main_machine")?,
            main_machine: row.get("main_machine_name")?,
        },
        is_ending: row.get("is_ending")?,
        is_unsent: row.get("is_unsent")?,
        send_problem: row.get("send_problem")?,
        has_newest: row.get("has_newest")?,
        sent_as_of: time(row, "sent_as_of")?,
    })
}

impl Handling<'_> {
    /// The Main Machine does not know what the message `id` means. `false` if that was not the last
    /// one about being away.
    pub fn away_is_not_understood(&self, id: &str) -> Result<bool, StoreError> {
        let record = "UPDATE said_away SET is_not_understood = 1 WHERE message = ?1";
        Ok(self.0.execute(record, [id])? > 0)
    }
}

impl Store {
    /// Tell the Main Machine of every board that this computer has joined that it leaves for a
    /// while, or that it is back if it is not `away`. With `keep` it finishes here what it has.
    ///
    /// Whoever calls this has to call `live_connection::wake` afterwards.
    pub fn say_away(&mut self, away: bool, keep: bool) -> Result<(), StoreError> {
        let boards = self.joined_boards()?;
        let tx = self.write_tx()?;
        let payload = serde_json::to_value(AwayPayload {
            format: MESSAGE_FORMAT,
            away,
            keep,
        })?;
        for board in boards {
            let message = NewMessage {
                board: &board.hub_id,
                to: &board.main_machine_id,
                kind: AWAY,
                payload: payload.clone(),
                file: None,
            };
            let id = send_in_tx(&tx, &message)?;
            tx.execute(
                "INSERT OR REPLACE INTO said_away (hub_board_id, message, away, at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![board.hub_id, id, away, now_rfc3339()],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// What this computer has said last, for each board that it has joined.
    pub fn said_away(&self) -> Result<Vec<SaidAway>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT j.*, s.away, s.at, s.is_not_understood, o.refused, o.problem
             FROM said_away s JOIN joined_board j ON j.hub_board_id = s.hub_board_id
                  LEFT JOIN outgoing_message o ON o.id = s.message
             ORDER BY j.slug, j.board_id",
        )?;
        let said = stmt.query_map([], map_said_away)?;
        Ok(said.collect::<rusqlite::Result<_>>()?)
    }

    /// The name of a Main Machine that is too old to know what this computer has told it, if the
    /// human has not heard of that yet. From now on they have.
    pub fn claim_too_old(&mut self) -> Result<Option<String>, StoreError> {
        // Every step asks, and there is almost never any. This does not write then.
        let untold = "SELECT 1 FROM said_away WHERE is_not_understood AND NOT is_told";
        if !self.conn.prepare_cached(untold)?.exists([])? {
            return Ok(None);
        }
        let mut stmt = self.conn.prepare_cached(
            "UPDATE said_away SET is_told = 1
             WHERE is_not_understood AND NOT is_told
               AND hub_board_id = (SELECT s.hub_board_id FROM said_away s
                                   JOIN joined_board j ON j.hub_board_id = s.hub_board_id
                                   WHERE s.is_not_understood AND NOT s.is_told LIMIT 1)
             RETURNING (SELECT j.main_machine FROM joined_board j
                        WHERE j.hub_board_id = said_away.hub_board_id)",
        )?;
        Ok(stmt.query_row([], |row| row.get(0)).optional()?)
    }

    /// The items that came from the boards that this computer has joined, in the order in which
    /// they came. Those that are over are among them.
    pub fn items_here(&self) -> Result<Vec<ItemHere>, StoreError> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT r.*, j.board_id, j.slug AS board_slug, j.main_machine AS main_machine_name,
                    COALESCE(r.stop_reason = 'taken_back'
                             AND ({UNSETTLED} OR {LAST_IS_WANTED}), 0) AS is_ending,
                    EXISTS (SELECT 1 FROM outgoing_message o
                            WHERE NOT o.refused AND o.hub_board_id = r.hub_board_id
                              AND o.key = r.key) AS is_unsent,
                    (SELECT o.problem FROM outgoing_message o
                     WHERE NOT o.refused AND o.hub_board_id = r.hub_board_id AND o.key = r.key
                       AND o.problem IS NOT NULL
                     ORDER BY o.failed_at DESC LIMIT 1) AS send_problem,
                    COALESCE((SELECT m.is_sent OR NOT EXISTS (
                                       SELECT 1 FROM outgoing_message o WHERE o.id = m.id)
                              FROM progress_message m WHERE m.dispatch = r.id
                              ORDER BY m.seq DESC LIMIT 1), 1) AS has_newest,
                    (SELECT m.at FROM progress_message m WHERE m.dispatch = r.id AND m.is_sent
                       AND NOT EXISTS (SELECT 1 FROM sent_progress s
                                       WHERE s.dispatch = r.id AND s.not_understood)
                     ORDER BY m.seq DESC LIMIT 1) AS sent_as_of
             FROM received_dispatch r JOIN joined_board j ON j.hub_board_id = r.hub_board_id
             LEFT JOIN item ON item.id = r.item_id
             WHERE r.superseded_at IS NULL ORDER BY r.seq"
        ))?;
        let mut rows = stmt.query([])?;
        let mut here = Vec::new();
        while let Some(row) = rows.next()? {
            here.push(map_item_here(row)?);
        }
        Ok(here)
    }
}
