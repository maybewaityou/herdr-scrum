//! How a board stands, in the numbers that it shows once it is open.

use std::collections::HashSet;

use jiff::Timestamp;

use super::joined_boards::{self, CopyOnHand};
use super::{aliases_in_copy, your_turns};
use crate::config::Config;
use crate::domain::{
    Board, JoinedBoard, SharedBoard, Sprint, SprintProgress, Status, machine_display_name,
};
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
    /// Set if it is the board of another Machine that is shown here.
    pub joined: Option<JoinedOverview>,
}

/// How it goes with the copy of a joined board.
#[derive(Debug, Clone)]
pub struct JoinedOverview {
    pub joined: JoinedBoard,
    /// The alias of its Main Machine, if the copy has one.
    pub main_alias: Option<String>,
    /// When the copy was made that the numbers are from. `None` if there is none here.
    pub made_at: Option<Timestamp>,
    /// Why there is no newer one, or none.
    pub trouble: Option<String>,
}

impl JoinedOverview {
    /// How the Main Machine is shown to the human. The CLI keeps to its name.
    pub fn main_machine_shown(&self) -> &str {
        machine_display_name(&self.joined.main_machine, self.main_alias.as_deref())
    }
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
        in_progress: store.count_items_in_column(board.id, Status::InProgress)?,
        blocked: store.count_items_in_column(board.id, Status::Blocked)?,
        your_turns: your_turns(store, &board, config)?,
        shared: store.shared_board(board.id)?,
        joined: None,
        board,
    })
}

/// The same for the board that is joined in place of `own`, from its copy.
pub fn joined_overview(
    store: &Store,
    config: &Config,
    own: Board,
    joined: JoinedBoard,
    copy: Result<Option<CopyOnHand<'_>>, String>,
) -> Result<BoardOverview, StoreError> {
    let trouble = joined_boards::trouble(store, &joined).map(|trouble| trouble.to_string());
    let trouble = copy.as_ref().err().cloned().or(trouble);
    let copy = copy.ok().flatten();
    let mut overview = match copy {
        Some(copy) => board_overview(copy.store, config, copy.board.clone())?,
        None => board_overview(store, config, own.clone())?,
    };
    // By its own id and slug, it is found on this computer.
    overview.board = Board {
        name: overview.board.name,
        ..own
    };
    let main_alias = match copy {
        Some(copy) => aliases_in_copy(copy.store)?.remove(&joined.main_machine),
        None => None,
    };
    overview.joined = Some(JoinedOverview {
        joined,
        main_alias,
        made_at: copy.map(|copy| copy.made_at),
        trouble,
    });
    Ok(overview)
}
