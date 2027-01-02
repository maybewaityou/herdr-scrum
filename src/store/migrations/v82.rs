//! v82 (M20) adds what has become of the Change Requests that this computer has sent for the
//! Joined Boards.
//!
//! `asked_change` has them by the id of the `change` message. `key` is NULL for an item that is to
//! be created. `state` says how far it is; `answer` has what the Main Machine has said, as JSON,
//! and `reason` why the Hub did not take the request. A row stays for as long as an answer can
//! come, because also a late one says something that the human does not know yet.
//!
//! They belong to the connection of this computer: a backup, a restore and a copy leave them out.

use rusqlite::Connection;

pub(super) fn upgrade(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        "
CREATE TABLE IF NOT EXISTS asked_change (
  seq INTEGER PRIMARY KEY,
  id TEXT NOT NULL UNIQUE,
  hub_board_id TEXT NOT NULL,
  to_machine TEXT NOT NULL,
  key TEXT,
  expires_at TEXT NOT NULL,
  state TEXT NOT NULL CHECK(state IN ('open','late','answered','not_understood','not_sent',
                                      'not_picked_up','refused')),
  answer TEXT,
  reason TEXT
);
",
    )
}
