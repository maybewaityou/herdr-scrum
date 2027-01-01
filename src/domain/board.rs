//! A Board, and whether two of them are the same one.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Board {
    pub id: i64,
    pub slug: String,
    pub name: String,
    pub repo_root: Option<String>,
    /// Shared workspace bound to this board when `workspace_mode = "shared"`: the one
    /// in the Herdr session that this process asks.
    pub workspace_id: Option<String>,
    /// To the microsecond, but only to the second for a board from an older version; see
    /// [`Self::is_same`].
    pub created_at: String,
    pub archived_at: Option<String>,
}

impl Board {
    /// Whether `other` is this board, which may have been renamed or archived since. The
    /// id does not tell: once a board is deleted, a new one gets it. The slug is the same
    /// as well if the new one is for the same repository.
    pub fn is_same(&self, other: &Self) -> bool {
        (self.id, &self.slug, &self.created_at) == (other.id, &other.slug, &other.created_at)
    }
}
