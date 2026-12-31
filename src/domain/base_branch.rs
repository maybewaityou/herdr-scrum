//! The Base Branch of a Shared Board on its way from the Main Machine to the others.

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

/// Why the Base Branch of a Machine did not follow the last `base` from the Main Machine, as the
/// Machine tells it. The codes that the protocol names are in [`not_followed`]; a Main Machine
/// shows the `reason` of a code it does not know.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotFollowed {
    /// The branch that did not follow, the one of the last `base`.
    pub branch: String,
    /// One of [`not_followed`], or a code that a newer version has added.
    pub code: String,
    /// What the human can read on that Machine. It may name paths and files there, and it does
    /// not say how long something has lasted.
    pub reason: String,
}

/// The codes that the protocol of the Hub names in [`NotFollowed`].
pub mod not_followed {
    pub const NOT_ARRIVED: &str = "not_arrived";
    pub const NO_BRANCH: &str = "no_branch";
    pub const UNFINISHED: &str = "unfinished";
    pub const OWN_COMMITS: &str = "own_commits";
    pub const REWRITTEN: &str = "rewritten";
    pub const UNCOMMITTED_CHANGES: &str = "uncommitted_changes";
    pub const UNTRACKED_FILES: &str = "untracked_files";
    pub const HALF_WRITTEN: &str = "half_written";
    pub const WRITE_FAILED: &str = "write_failed";
    pub const GIT_TOO_OLD: &str = "git_too_old";
    pub const BUSY: &str = "busy";
    pub const FAILED: &str = "failed";
}

/// What a Machine has last told its Main Machine in a `has`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineCommits {
    pub machine_id: String,
    /// First the commit that its Base Branch is at.
    pub commits: Vec<String>,
    /// Why its branch did not follow, if it did not.
    pub not_followed: Option<NotFollowed>,
}

/// What the Main Machine has sent last to one of the Machines that have joined its board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentBase {
    pub branch: String,
    /// Where the branch was.
    pub commit: String,
    /// The id of the message.
    pub message: String,
    /// What the other Machine had last said that it has. The message builds on that.
    pub built_on: Vec<String>,
    pub at: Option<Timestamp>,
    /// Something has happened after which the message may have no effect any more.
    pub is_unsure: bool,
}

/// What this computer has received last from the Main Machine of a board that it has joined.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceivedBase {
    pub branch: String,
    /// Where the branch is on the Main Machine.
    pub commit: String,
    /// The SHA-256 of the Bundle, if there is one.
    pub file: Option<String>,
    /// The id of the message.
    pub message: String,
    /// The commits that the Main Machine was told about after this message.
    pub told: Option<Vec<String>>,
    /// Why the branch did not follow, as the Main Machine was told with those commits. `None`
    /// if it followed, or if this computer has not told it yet.
    pub told_not_followed: Option<NotFollowed>,
    /// What went wrong when this was last tried.
    pub problem: Option<String>,
}
