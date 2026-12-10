use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Board {
    pub id: i64,
    pub slug: String,
    pub name: String,
    pub repo_root: Option<String>,
    /// Shared workspace bound to this board when `workspace_mode = "shared"`.
    pub workspace_id: Option<String>,
    pub created_at: String,
    pub archived_at: Option<String>,
}
