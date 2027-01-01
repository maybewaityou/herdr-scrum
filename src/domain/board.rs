//! A Board, and whether two of them are the same one.

use serde::{Deserialize, Serialize};

/// Whether `slug` is one that this program makes for a board: lowercase letters, digits and
/// single hyphens in between, such as `herdr-scrum`. A slug goes into commands that agents run,
/// so a Hub or a backup must not bring any other text.
pub fn is_valid_board_slug(slug: &str) -> bool {
    !slug.is_empty()
        && !slug.starts_with('-')
        && !slug.ends_with('-')
        && !slug.contains("--")
        && slug
            .chars()
            .all(|symbol| symbol.is_ascii_lowercase() || symbol.is_ascii_digit() || symbol == '-')
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_board_slug_is_what_slugify_makes() {
        for slug in ["herdr-scrum", "demo", "api-2", "default", "123", "a"] {
            assert!(is_valid_board_slug(slug), "{slug}");
        }
        for slug in [
            "",
            "Demo",
            "demo_test",
            "demo test",
            "-demo",
            "demo-",
            "de-mo--x",
            "看板",
            "s-1; rm",
        ] {
            assert!(!is_valid_board_slug(slug), "{slug}");
        }
    }
}
