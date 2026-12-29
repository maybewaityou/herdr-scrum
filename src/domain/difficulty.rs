//! How hard it is to get an item right.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use super::Message;
use super::item::{DomainError, Item};

/// How hard it is to get an item right, from the lowest to the highest. The points of an item
/// say how much work it is, which is something else.
///
/// The default is what an item without one counts as, see [`Item::assumed_difficulty`].
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Difficulty {
    Easy,
    #[default]
    Medium,
    Hard,
}

impl Difficulty {
    pub const ALL: [Self; 3] = [Self::Easy, Self::Medium, Self::Hard];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Easy => "easy",
            Self::Medium => "medium",
            Self::Hard => "hard",
        }
    }

    /// All there are, for whoever has written something else.
    pub fn names() -> String {
        Self::ALL.map(Self::as_str).join(", ")
    }

    /// Whether a Machine with this Difficulty Limit takes an item that is this hard. One without
    /// a limit takes all.
    pub fn is_within(self, limit: Option<Self>) -> bool {
        limit.is_none_or(|limit| self <= limit)
    }

    /// How hard an item is with this difficulty, or without any, for a sentence about that.
    pub fn rating(difficulty: Option<Self>) -> Message {
        let rating = difficulty.map_or("medium by default", Self::as_str);
        Message::new(rating, [])
    }
}

impl fmt::Display for Difficulty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Difficulty {
    type Err = DomainError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let name = value.trim().to_ascii_lowercase();
        let known = Self::ALL.into_iter().find(|known| known.as_str() == name);
        known.ok_or(DomainError::UnknownDifficulty)
    }
}

impl Item {
    /// The difficulty to go by. Nobody has to say how hard an item is, and one of which nobody
    /// has said it counts as [`Difficulty::Medium`].
    pub fn assumed_difficulty(&self) -> Difficulty {
        self.difficulty.unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_goes_from_easy_to_hard() {
        assert!(Difficulty::Easy < Difficulty::Medium && Difficulty::Medium < Difficulty::Hard);
        assert_eq!(Difficulty::names(), "easy, medium, hard");
        for difficulty in Difficulty::ALL {
            assert_eq!(difficulty.as_str().parse(), Ok(difficulty));
            let json = serde_json::to_value(difficulty).expect("json");
            assert_eq!(json, difficulty.as_str());
        }
    }

    #[test]
    fn a_machine_takes_what_is_not_harder_than_its_limit() {
        use Difficulty::{Easy, Hard, Medium};
        for (limit, taken) in [
            (None, &[Easy, Medium, Hard][..]),
            (Some(Hard), &[Easy, Medium, Hard]),
            (Some(Medium), &[Easy, Medium]),
            (Some(Easy), &[Easy]),
        ] {
            let all = Difficulty::ALL.into_iter();
            let within: Vec<_> = all.filter(|it| it.is_within(limit)).collect();
            assert_eq!(within, taken, "{limit:?}");
        }
    }

    #[test]
    fn what_is_none_of_them_is_refused_with_their_names() {
        assert_eq!(" Hard ".parse(), Ok(Difficulty::Hard));
        for wrong in ["", "tricky", "3"] {
            let error = wrong.parse::<Difficulty>().expect_err(wrong);
            assert_eq!(
                error.to_string(),
                "the difficulty must be one of easy, medium, hard"
            );
        }
    }

    #[test]
    fn an_item_without_one_counts_as_medium() {
        let item = |difficulty: Option<&str>| -> Item {
            let mut item = serde_json::json!({
                "id": 1, "board_id": 1, "key": "S-1", "kind": "task", "title": "work",
                "description": null, "acceptance": null, "status": "ready", "priority": 3,
                "points": null, "sprint_id": null, "workspace_id": null, "pane_id": null,
                "tab_id": null, "agent_name": null, "blocked_by": null, "labels": [],
                "external_ref": null, "created_at": "2026-12-29T00:00:00Z",
                "updated_at": "2026-12-29T00:00:00Z", "completed_at": null
            });
            if let Some(difficulty) = difficulty {
                item["difficulty"] = difficulty.into();
            }
            serde_json::from_value(item).expect("item")
        };
        let bare = item(None);
        assert_eq!(bare.assumed_difficulty(), Difficulty::Medium);
        let json = serde_json::to_value(&bare).expect("json");
        assert_eq!(json.get("difficulty"), None, "it says nothing about it");
        assert_eq!(item(Some("hard")).assumed_difficulty(), Difficulty::Hard);
        assert_eq!(item(Some("easy")).assumed_difficulty(), Difficulty::Easy);
    }
}
