//! The Base Branch of a Shared Board on its way from the Main Machine to the others.

use jiff::Timestamp;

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
    /// What went wrong when this was last tried.
    pub problem: Option<String>,
}
