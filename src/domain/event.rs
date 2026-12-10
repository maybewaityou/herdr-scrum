use serde::{Deserialize, Serialize};

use super::status::Status;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ItemEvent {
    pub id: i64,
    pub item_id: i64,
    pub at: String,
    pub kind: String,
    pub from_status: Option<Status>,
    pub to_status: Option<Status>,
    pub note: Option<String>,
}
