//! Jumping in Herdr to where an item is being worked on.

use std::fmt;
use std::path::Path;

use serde::Serialize;

use super::boot::waiting_agent;
use super::start::{item_label, worktree_branch};
use crate::domain::{Board, FinalizeState, Item, ItemFinalize, ItemReview, Status};
use crate::herdr::client::HerdrError;
use crate::herdr::{Herdr, WorktreeEntry};
use crate::store::{Store, StoreError};

/// Where the jump went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Focused {
    pub key: String,
    #[serde(flatten)]
    pub place: Place,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "place", content = "target", rename_all = "snake_case")]
pub enum Place {
    Agent(String),
    Tab(String),
    Workspace(String),
    /// Path of a worktree that had no open workspace until now.
    Worktree(String),
}

impl Focused {
    pub fn message(&self) -> Message {
        let key = self.key.clone();
        match &self.place {
            Place::Agent(agent) => Message::new("focused agent {} of {}", [agent.clone(), key]),
            Place::Tab(_) => Message::new("{}: its agent is not running; focused its tab", [key]),
            Place::Workspace(_) => {
                Message::new("{}: its agent is not running; focused its workspace", [key])
            }
            Place::Worktree(_) => {
                Message::new("{}: its agent is not running; reopened its worktree", [key])
            }
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum FocusError {
    #[error("{}", .0.message())]
    Nowhere(Nowhere),

    #[error(transparent)]
    Store(#[from] StoreError),

    #[error(transparent)]
    Herdr(#[from] HerdrError),
}

/// Why there is no place to jump to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Nowhere {
    NotStarted { key: String },
    Merged { key: String, base: String },
    Unlinked { key: String },
    Closed { key: String },
}

impl Nowhere {
    /// Kept short: the TUI has one line for it.
    pub fn message(&self) -> Message {
        match self {
            Self::NotStarted { key } => Message::new("{} has not been started yet", [key.clone()]),
            Self::Merged { key, base } => Message::new(
                "{} is merged into {}; its worktree is gone",
                [key.clone(), base.clone()],
            ),
            Self::Unlinked { key } => {
                Message::new("{} has no agent, workspace or worktree", [key.clone()])
            }
            Self::Closed { key } => {
                Message::new("{}: its agent, tab and workspace are closed", [key.clone()])
            }
        }
    }
}

/// A text that the TUI translates: each `{}` in the template stands for the next
/// value. Displaying it gives the English text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub template: &'static str,
    pub values: Vec<String>,
}

impl Message {
    fn new<const N: usize>(template: &'static str, values: [String; N]) -> Self {
        Self {
            template,
            values: values.into(),
        }
    }
}

impl fmt::Display for Message {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut values = self.values.iter();
        for (index, text) in self.template.split("{}").enumerate() {
            if index > 0 {
                f.write_str(values.next().map_or("", String::as_str))?;
            }
            f.write_str(text)?;
        }
        Ok(())
    }
}

/// The surfaces recorded for whoever works on an item.
struct Seat {
    /// What `herdr agent focus` accepts: a name, or the pane the agent is in.
    agent: Option<String>,
    tab: Option<String>,
    workspace: Option<String>,
}

impl Seat {
    /// The Finalizer or Reviewer while its round is under way, otherwise the
    /// Developer Agent.
    fn of(store: &Store, item: &Item) -> Result<Self, StoreError> {
        let finalize = store.current_finalize(item.id)?;
        if let Some(finalize) = finalize.filter(ItemFinalize::is_pending) {
            return Ok(Self {
                agent: Some(finalize.agent),
                tab: finalize.tab_id,
                workspace: finalize.workspace_id,
            });
        }
        let review = store.current_review(item.id)?;
        if let Some(review) = review.filter(ItemReview::is_pending) {
            return Ok(Self {
                agent: Some(review.reviewer_agent),
                tab: review.reviewer_tab,
                workspace: review.reviewer_workspace,
            });
        }
        Ok(Self {
            agent: item.agent_name.clone().or_else(|| item.pane_id.clone()),
            tab: item.tab_id.clone(),
            workspace: item.workspace_id.clone(),
        })
    }

    fn is_empty(&self) -> bool {
        self.agent.is_none() && self.tab.is_none() && self.workspace.is_none()
    }

    /// Whether the recorded ids can still be those of this item.
    ///
    /// After a restart Herdr gives the id of a closed workspace to a new one,
    /// and its tabs count from 1 again. An item with a worktree works in the
    /// workspace of that worktree or in the board's shared one; anywhere else
    /// may be another item by now.
    fn is_current(&self, worktree: Option<&WorktreeEntry>, shared: Option<&str>) -> bool {
        match (self.workspace.as_deref(), worktree) {
            (Some(workspace), Some(worktree)) => {
                worktree.open_workspace_id.as_deref() == Some(workspace)
                    || shared == Some(workspace)
            }
            _ => true,
        }
    }
}

/// Focus the agent that works on `key`. If it is not running, focus the tab or
/// workspace it was in, or else the item's worktree, reopened if necessary.
pub fn focus_item(
    store: &Store,
    herdr: &Herdr,
    board: &Board,
    key: &str,
) -> Result<Focused, FocusError> {
    let item = store
        .get_item(board.id, key)?
        .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
    let mut seat = Seat::of(store, &item)?;
    // Nothing goes on before that one has an answer.
    let waiting = waiting_agent(herdr, board, &item).and_then(|agent| agent.name);
    if waiting.is_some() {
        seat.agent = waiting;
    }
    let focused = |place| {
        Ok(Focused {
            key: item.key.clone(),
            place,
        })
    };

    if let Some(agent) = &seat.agent
        && reached(herdr.agent_focus(agent))?
    {
        return focused(Place::Agent(agent.clone()));
    }

    // A failure to list worktrees must not keep the user from an open tab.
    let listed = item_worktree(herdr, board, &item);
    let worktree = listed.as_ref().ok().and_then(Option::as_ref);
    // A start may have bound the board to its workspace after `board` was read.
    let shared = store
        .board_by_id(board.id)?
        .and_then(|board| board.workspace_id);
    if seat.is_current(worktree, shared.as_deref()) {
        if let Some(tab) = &seat.tab
            && reached(herdr.tab_focus(tab))?
        {
            return focused(Place::Tab(tab.clone()));
        }
        if let Some(workspace) = &seat.workspace
            && reached(herdr.workspace_focus(workspace))?
        {
            return focused(Place::Workspace(workspace.clone()));
        }
    }

    if let Some(worktree) = worktree {
        if let Some(workspace) = &worktree.open_workspace_id
            && reached(herdr.workspace_focus(workspace))?
        {
            return focused(Place::Workspace(workspace.clone()));
        }
        if let Some(repo) = &board.repo_root {
            herdr.worktree_open(Path::new(repo), &worktree.path, &item_label(&item), true)?;
            return focused(Place::Worktree(worktree.path.clone()));
        }
    }
    listed?;
    Err(FocusError::Nowhere(nowhere(store, &item, &seat)?))
}

/// `false` when what should have the focus no longer exists.
fn reached(result: Result<(), HerdrError>) -> Result<bool, HerdrError> {
    match result {
        Ok(()) => Ok(true),
        Err(error) if error.is_not_found() => Ok(false),
        Err(error) => Err(error),
    }
}

fn item_worktree(
    herdr: &Herdr,
    board: &Board,
    item: &Item,
) -> Result<Option<WorktreeEntry>, HerdrError> {
    let Some(repo) = board.repo_root.as_deref().map(Path::new) else {
        return Ok(None);
    };
    if !repo.is_dir() {
        return Ok(None);
    }
    let branch = worktree_branch(board, item);
    match herdr.worktree_list(repo) {
        Ok(listed) => Ok(listed.worktrees.into_iter().find(|worktree| {
            worktree.branch.as_deref() == Some(branch.as_str())
                && worktree.is_linked_worktree
                && !worktree.is_prunable
        })),
        Err(error) if error.is_not_git() => Ok(None),
        Err(error) => Err(error),
    }
}

fn nowhere(store: &Store, item: &Item, seat: &Seat) -> Result<Nowhere, StoreError> {
    let key = item.key.clone();
    if !seat.is_empty() {
        return Ok(Nowhere::Closed { key });
    }
    if matches!(item.status, Status::Backlog | Status::Ready) {
        return Ok(Nowhere::NotStarted { key });
    }
    // Without a branch there was nothing to merge.
    let merged = store
        .current_finalize(item.id)?
        .filter(|round| item.status == Status::Done && round.state == FinalizeState::Completed)
        .filter(|round| round.head_ref.is_some())
        .and_then(|round| round.base_ref);
    Ok(match merged {
        Some(base) => Nowhere::Merged { key, base },
        None => Nowhere::Unlinked { key },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_reads_as_english_until_it_is_translated() {
        let merged = Nowhere::Merged {
            key: "S-1".to_string(),
            base: "main".to_string(),
        };
        assert_eq!(
            merged.message().to_string(),
            "S-1 is merged into main; its worktree is gone"
        );
    }
}
