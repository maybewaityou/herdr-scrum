//! Extra Changes: what a merge commit changes in files that Git merges without a conflict.

use serde::{Deserialize, Serialize};

use super::{EventKind, ItemEvent, Message, event_note, short_commit};

/// The Extra Changes of one merge commit. The history keeps them in `item_event.payload_json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtraChanges {
    /// The merge commit.
    pub commit: String,
    /// The first files that it changes like that, at most [`Self::LISTED`].
    pub files: Vec<String>,
    /// How many others there are.
    #[serde(default)]
    pub more: usize,
    /// The command that shows how the commit differs from what Git makes of the same merge.
    pub command: String,
}

impl ExtraChanges {
    /// How many files are named. The command shows all of them.
    pub const LISTED: usize = 8;

    pub fn new(commit: String, mut files: Vec<String>, command: String) -> Self {
        let more = files.len().saturating_sub(Self::LISTED);
        files.truncate(Self::LISTED);
        Self {
            commit,
            files,
            more,
            command,
        }
    }

    /// Those of all merge commits that the history of an item names, the oldest first.
    pub fn in_history(events: &[ItemEvent]) -> Vec<&Self> {
        let of_merges = events
            .iter()
            .filter(|event| event.is(EventKind::ExtraChanges));
        of_merges
            .filter_map(|event| event.extra_changes.as_ref())
            .collect()
    }

    /// What the history and the commands say.
    pub fn note(&self) -> Message {
        let (commit, files) = (
            short_commit(&self.commit).to_string(),
            self.files.join(", "),
        );
        let command = self.command.clone();
        match self.more {
            0 => Message::new(event_note::EXTRA_CHANGES, [commit, files, command]),
            more => Message::new(
                event_note::EXTRA_CHANGES_MORE,
                [commit, files, more.to_string(), command],
            ),
        }
    }

    /// The commit and its files, in one line of the details.
    pub fn summary(&self) -> Message {
        let (commit, files) = (
            short_commit(&self.commit).to_string(),
            self.files.join(", "),
        );
        match self.more {
            0 => Message::new("{} · {}", [commit, files]),
            more => Message::new("{} · {} and {} more", [commit, files, more.to_string()]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(count: usize) -> ExtraChanges {
        let files = (1..=count)
            .map(|number| format!("src/{number}.rs"))
            .collect();
        let command = "git -C /demo show --remerge-diff 1a2b3c4d".to_string();
        ExtraChanges::new("1a2b3c4d5e6f".to_string(), files, command)
    }

    #[test]
    fn at_most_eight_files_are_named_and_the_others_counted() {
        let (two, eight, eleven) = (of(2), of(8), of(11));
        assert_eq!(
            two.note().to_string(),
            "merge commit 1a2b3c4 also changes files that had no conflict: src/1.rs, src/2.rs; \
             see `git -C /demo show --remerge-diff 1a2b3c4d`"
        );
        assert_eq!(two.summary().to_string(), "1a2b3c4 · src/1.rs, src/2.rs");
        assert_eq!((eight.files.len(), eight.more), (8, 0));
        assert_eq!((eleven.files.len(), eleven.more), (8, 3));
        let note = eleven.note().to_string();
        assert!(note.contains("src/8.rs and 3 more; see `git"), "{note}");
        let line = eleven.summary().to_string();
        assert!(line.ends_with("src/8.rs and 3 more"), "{line}");
    }
}
