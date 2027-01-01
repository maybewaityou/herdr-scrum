//! The Product Goal of a board, and whether it is active, achieved or abandoned.

use serde::{Deserialize, Serialize};

/// Lifecycle of a Product Goal. A board has at most one active goal; achieved
/// and abandoned goals stay as history.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProductGoalState {
    Active,
    Achieved,
    Abandoned,
}

impl ProductGoalState {
    pub fn as_str(self) -> &'static str {
        match self {
            ProductGoalState::Active => "active",
            ProductGoalState::Achieved => "achieved",
            ProductGoalState::Abandoned => "abandoned",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "active" => Some(ProductGoalState::Active),
            "achieved" => Some(ProductGoalState::Achieved),
            "abandoned" => Some(ProductGoalState::Abandoned),
            _ => None,
        }
    }
}

impl std::fmt::Display for ProductGoalState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The long-term objective the Product Backlog is ordered toward.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProductGoal {
    pub id: i64,
    pub board_id: i64,
    pub text: String,
    pub state: ProductGoalState,
    pub created_at: String,
    #[serde(default)]
    pub closed_at: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}
