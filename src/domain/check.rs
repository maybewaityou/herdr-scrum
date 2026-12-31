//! Check rounds: runs of an item's Definition of Done checks, started by its agent
//! before it reports, by Automatic Review or by a human.

use serde::Serialize;

/// Lifecycle of one check round.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckState {
    /// Requested, but no process runs the checks yet.
    Pending,
    Running,
    Passed,
    Failed,
    /// Ended without a result.
    Cancelled,
}

impl CheckState {
    pub fn as_str(self) -> &'static str {
        match self {
            CheckState::Pending => "pending",
            CheckState::Running => "running",
            CheckState::Passed => "passed",
            CheckState::Failed => "failed",
            CheckState::Cancelled => "cancelled",
        }
    }

    /// Label for cards and details. A cancelled round is only shown while the
    /// item still waits for its result, so there it means an interruption.
    pub fn label(self) -> &'static str {
        match self {
            CheckState::Pending | CheckState::Running => "checking",
            CheckState::Passed => "checks passed",
            CheckState::Failed => "checks failed",
            CheckState::Cancelled => "checks interrupted",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "pending" => Some(CheckState::Pending),
            "running" => Some(CheckState::Running),
            "passed" => Some(CheckState::Passed),
            "failed" => Some(CheckState::Failed),
            "cancelled" => Some(CheckState::Cancelled),
            _ => None,
        }
    }
}

/// One check round. Its results are a `dod_checked` event of the item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CheckRound {
    pub id: i64,
    #[serde(skip)]
    pub item_id: i64,
    pub state: CheckState,
    pub requested_at: String,
    /// When some process set out to open the tab for this round.
    pub opened_at: Option<String>,
    pub workspace_id: Option<String>,
    pub tab_id: Option<String>,
    /// The commit that is checked. `None` until the checks run, and also when
    /// what they run on is not exactly a commit; see [`super::DodCheckResult`].
    pub commit: Option<String>,
    pub note: Option<String>,
    pub finished_at: Option<String>,
}

impl CheckRound {
    /// Why a round ended without a result.
    pub const STOPPED: &str = "they were stopped before the end";
    pub const NEVER_RAN: &str = "their tab never ran them";
    /// The item, and the command that brings the worktree back. Whatever else needs that says
    /// it in the same words.
    pub const WORKTREE_GONE: &str =
        "{} cannot be checked: its branch has no worktree here; open it again with `{}`";
    /// The item, and the command that switches its worktree back to its branch. Nothing was
    /// changed: the directory may hold somebody's work.
    pub const WORKTREE_ELSEWHERE: &str = "{}: its worktree is on another branch or a detached HEAD; switch back to the item's \
         branch in it with `{}`";
    /// The item, the locked worktree, the lock reason and the command that unlocks it.
    pub const WORKTREE_LOCKED: &str = "{}: its worktree {} is locked ({}), so its registration stays; unlock it with `{}` if \
         the directory is gone";
    /// The same for a lock without a reason.
    pub const WORKTREE_LOCKED_NO_REASON: &str = "{}: its worktree {} is locked, so its registration stays; unlock it with `{}` if the \
         directory is gone";

    /// What there is to know besides the label, if anything: a template that
    /// the TUI translates, and the value for its `{}`.
    pub fn detail(&self) -> Option<(&'static str, String)> {
        match self.state {
            CheckState::Pending if self.opened_at.is_none() => {
                Some(("the next sync starts them", String::new()))
            }
            CheckState::Pending | CheckState::Running => Some(("tab {}", self.tab_id.clone()?)),
            CheckState::Passed | CheckState::Failed => Some((
                "commit {}",
                short_commit(self.commit.as_deref()?).to_string(),
            )),
            CheckState::Cancelled => {
                let note = self.note.clone()?;
                let known = [Self::STOPPED, Self::NEVER_RAN];
                match known.into_iter().find(|known| *known == note) {
                    Some(known) => Some((known, String::new())),
                    None => Some(("{}", note)),
                }
            }
        }
    }
}

/// A commit id as people read it.
pub fn short_commit(commit: &str) -> &str {
    commit.get(..7).unwrap_or(commit)
}
