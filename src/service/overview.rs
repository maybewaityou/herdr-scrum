//! How a board stands, in the numbers that it shows once it is open.

use std::collections::HashSet;

use super::your_turns;
use crate::config::Config;
use crate::domain::{Board, SharedBoard, Sprint, SprintProgress, Status};
use crate::store::{Store, StoreError};

#[derive(Debug, Clone)]
pub struct BoardOverview {
    pub board: Board,
    /// The active sprint, and how much of it is done.
    pub sprint: Option<(Sprint, SprintProgress)>,
    pub in_progress: u32,
    pub blocked: u32,
    /// The keys of the items that wait for the human.
    pub your_turns: HashSet<String>,
    /// Set if other Machines can see the board.
    pub shared: Option<SharedBoard>,
}

/// This only reads, so it leaves out what opening the board would change, such as the
/// states of agents that nobody has carried over yet.
pub fn board_overview(
    store: &Store,
    config: &Config,
    board: Board,
) -> Result<BoardOverview, StoreError> {
    let sprint = store.current_sprint(board.id)?;
    let sprint = sprint.map(|sprint| {
        let progress = store.sprint_progress(&sprint)?;
        Ok::<_, StoreError>((sprint, progress))
    });
    Ok(BoardOverview {
        sprint: sprint.transpose()?,
        in_progress: store.count_items_in_status(board.id, Status::InProgress)?,
        blocked: store.count_items_in_status(board.id, Status::Blocked)?,
        your_turns: your_turns(store, &board, config)?,
        shared: store.shared_board(board.id)?,
        board,
    })
}
