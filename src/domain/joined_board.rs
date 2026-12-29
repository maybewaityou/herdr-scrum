//! The boards of other Machines that this computer shows.

/// A Shared Board that this computer has joined. In its repository here, the copy of it takes
/// the place of the computer's own board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinedBoard {
    /// The own board, which has no items.
    pub board_id: i64,
    /// What the Hub calls the board that was joined.
    pub hub_id: String,
    /// Its slug on its Main Machine. The own board may have another one.
    pub slug: String,
    pub main_machine_id: String,
    /// The name of that Machine.
    pub main_machine: String,
}
