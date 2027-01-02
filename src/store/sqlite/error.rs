//! Errors returned by the store.

use std::path::PathBuf;

use crate::domain::{
    AgentRole, AutoReview, DomainError, MAX_SPRINT_DAYS, Message, SprintState, Status,
    TransitionError,
};

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("domain error: {0}")]
    Domain(#[from] DomainError),

    #[error("transition error: {0}")]
    Transition(#[from] TransitionError),

    #[error(
        "a debug build does not open the live board ({}); use a throwaway one:\n\
         T=$(mktemp -d) && mkdir \"$T/state\" \"$T/config\"\n\
         HERDR_PLUGIN_STATE_DIR=\"$T/state\" HERDR_PLUGIN_CONFIG_DIR=\"$T/config\" cargo run -- ...",
        .0.display()
    )]
    LiveBoardInDebugBuild(PathBuf),

    #[error(
        "the database was not upgraded from schema v{from} to v{to} and is unchanged, \
         because it could not be backed up to {}: {reason}",
        .dir.display()
    )]
    UpgradeBackupFailed {
        from: i64,
        to: i64,
        dir: PathBuf,
        reason: String,
    },

    /// The fields that an edit sets, and that somebody else has changed since it began.
    #[error("changed on the board in the meantime: {0}")]
    ChangedMeanwhile(String),

    #[error("board not found: {0}")]
    BoardNotFound(String),

    /// Each entry is the key of an item and what goes on with it.
    #[error("board {board} is in use:\n  - {}", .items.join("\n  - "))]
    BoardInUse { board: String, items: Vec<String> },

    /// The CLI adds how to end that.
    #[error("board {0} is shared: your other machines can see it, and the hub has a copy")]
    BoardShared(String),

    /// The CLI adds how to end that.
    #[error("board {0} is joined: a board of another machine is shown in its place")]
    BoardJoined(String),

    /// The items of the board would be out of sight, and nobody would notice.
    #[error("board {board} already has {items} item(s) here")]
    BoardHasItems { board: String, items: i64 },

    /// Work that comes from there could not tell where it belongs.
    #[error("the board is already joined here, in {repo}")]
    JoinedElsewhere { repo: String },

    /// Its version of the database.
    #[error("the copy is from a newer version of herdr-scrum (database version {0})")]
    NewerCopy(i64),
    /// The Hub would refuse it, so the change that it tells of is not made either.
    #[error(
        "this is too long to be sent to another machine: {size} KB, and at most {} KB are \
         possible; shorten it by {} KB",
        crate::domain::LARGEST_PAYLOAD / 1024,
        size.saturating_sub(crate::domain::LARGEST_PAYLOAD / 1024)
    )]
    MessageTooLong { size: usize },

    #[error(
        "the board already has an active Product Goal ({0}); mark it achieved or abandoned first"
    )]
    ActiveProductGoalExists(String),

    #[error("the Product Goal must not be empty")]
    EmptyProductGoal,

    #[error("the board has no active Product Goal")]
    NoActiveProductGoal,

    #[error("a cancelled sprint needs a reason (--reason)")]
    CancelReasonRequired,

    #[error("board slug already exists: {0}")]
    BoardSlugExists(String),

    #[error(
        "board slug \"{0}\" is not valid: a slug has lowercase letters, digits and single hyphens \
         in between, such as herdr-scrum"
    )]
    InvalidBoardSlug(String),

    #[error("backup version {0} is not supported (expected 1)")]
    UnsupportedBackupVersion(u32),

    #[error("duplicate item key in backup: {0}")]
    DuplicateItemKey(String),

    #[error(
        "item key \"{0}\" in the backup is not valid: an item key is S- followed by digits, such \
         as S-1"
    )]
    InvalidItemKey(String),

    #[error("item {key} references sprint id {sprint_id} that is not in the backup")]
    UnknownSprintReference { key: String, sprint_id: i64 },

    #[error("a burndown snapshot references sprint id {0} that is not in the backup")]
    UnknownSnapshotSprint(i64),

    #[error("sprint id {sprint_id} has two burndown snapshots of {day} in the backup")]
    DuplicateSnapshot { sprint_id: i64, day: String },

    #[error("backup events reference an unknown item key: {0}")]
    UnknownEventItem(String),

    #[error("backup has more than one active sprint")]
    MultipleActiveSprints,

    #[error("backup has duplicate sprint id: {0}")]
    DuplicateSprintId(i64),

    #[error("board name must not be empty")]
    EmptyBoardName,

    #[error("item not found: {0}")]
    ItemNotFound(String),

    #[error("item must be Ready before starting (currently {0})")]
    ItemNotReady(Status),

    #[error("item must be in Review before reviewing (currently {0})")]
    ItemNotInReview(Status),

    #[error("{key} is {}; only In Progress and Review items can be checked", .status.label())]
    ItemNotCheckable { key: String, status: Status },

    #[error("item {0} has a pending finalize; finish or cancel it before starting a review")]
    PendingFinalizeBlocksReview(String),

    #[error("item {0} already has a pending review")]
    ReviewAlreadyPending(String),

    #[error("item {0} has no pending review")]
    ReviewNotFound(String),

    #[error("item {0} was reported again, left Review, or somebody else deals with it")]
    AutoReviewOver(String),

    /// Only what is accepted without a human has to wait for them.
    #[error("{}", AutoReview::OPEN_DEPENDENCIES.replace("{}", .0))]
    OpenDependencies(String),

    #[error("review token for {0} does not match the reviewer's token")]
    ReviewTokenMismatch(String),

    #[error("item {0} cannot be reviewed by its own implementing agent")]
    ReviewSelfAgent(String),

    #[error("item {0} has a pending agent review; finish or cancel it before finalizing")]
    PendingReviewBlocksFinalize(String),

    #[error("item {0} already has a pending finalize")]
    FinalizeAlreadyPending(String),

    #[error("item {0} has no pending finalize")]
    FinalizeNotFound(String),

    #[error("finalize token for {0} does not match the finalizer's token")]
    FinalizeTokenMismatch(String),

    #[error("{key} is {}; only an item in Review can be returned for Rework", .status.label())]
    ReworkOutsideReview { key: String, status: Status },

    /// The CLI and the board each add how to cancel that.
    #[error("{key} is being reviewed by {agent}")]
    UnderReview { key: String, agent: String },

    /// Likewise.
    #[error("{key} is being merged by {agent}")]
    BeingMerged { key: String, agent: String },

    /// Likewise.
    #[error("{key} is already accepted and waits to be merged ({standing})")]
    WaitsToBeMerged { key: String, standing: Message },

    #[error("item {0} is not in the merge queue any more")]
    LeftMergeQueue(String),

    #[error("the agent of {0} has reported once more while it was being merged")]
    ReportedMeanwhile(String),

    /// The Finalizer that prepares it ahead has come to a result in this moment.
    #[error("what was prepared ahead for {0} has changed")]
    PreparedOtherwise(String),

    /// The CLI and the board each add how to take it out of the queue.
    #[error("{key} is already in the start queue ({standing})")]
    WaitsToBeStarted { key: String, standing: Message },

    #[error("another process is starting the agent of {0} at the moment")]
    BeingStarted(String),

    /// Only an item that nobody works on here can be assigned to a machine. The CLI and the
    /// board each add how to unlink it.
    #[error("{key} is linked to {agent} on this computer")]
    WorkedOnHere { key: String, agent: String },

    /// It cannot be started here, given to another machine or taken off the board meanwhile.
    #[error("{key} has been dispatched to {machine}")]
    Dispatched { key: String, machine: String },

    /// What is here of the item says nothing about the work on it.
    #[error("{key} is being worked on at {machine}, so its checks run there")]
    CheckedElsewhere { key: String, machine: String },

    /// So it cannot be taken back either.
    #[error("{0} is not at another machine")]
    NotDispatched(String),

    /// Only what is shared can be dispatched.
    #[error("the board of {0} is not shared with other machines")]
    BoardNotShared(String),

    /// The id of the dispatch.
    #[error("dispatch {0} is over")]
    DispatchOver(String),

    /// It was dispatched to this computer.
    #[error("{0} came from the main machine of its board, which accepts and merges it")]
    DecidedElsewhere(String),

    /// While this computer is connected to the Hub, items only go to Machines that it knows.
    /// The CLI and the board each add how to see or add them.
    #[error("no machine named {name} is registered with the hub; there are: {}", .registered.join(", "))]
    MachineNotRegistered {
        name: String,
        registered: Vec<String>,
    },

    /// Somebody took the item out of the start queue while its agent was being started.
    #[error("item {0} is not in the start queue any more")]
    LeftStartQueue(String),

    #[error("follow-up not found: #{0}")]
    FollowUpNotFound(i64),

    #[error("follow-up #{id} is already filed as {key}")]
    FollowUpFiled { id: i64, key: String },

    #[error("item must be Blocked before unblocking (currently {0})")]
    ItemNotBlocked(Status),

    /// The item is in the Blocked column, but its status is Review.
    #[error(
        "{key} goes on by itself once its {} has an answer; `item focus {key}` takes you there",
        .role.label()
    )]
    AgentWaits { key: String, role: AgentRole },

    #[error("{key} is {}; steps can only be reported while an item is In Progress", .status.label())]
    StepsOutsideInProgress { key: String, status: Status },

    #[error("cannot move a {0} item between sprints and backlog")]
    ItemNotPlannable(Status),

    #[error("no items to move")]
    NoItemsToMove,

    #[error("cannot rank {1} relative to {0}: different status or priority")]
    RankMismatch(String, String),

    #[error("rank anchor not found in the same list: {0}")]
    RankAnchorMissing(String),

    #[error("item {0} cannot be its own parent")]
    ParentSelf(String),

    #[error("parenting {0} under {1} would create a cycle")]
    ParentCycle(String, String),

    #[error("backup item {key} references parent id {parent_id} that is not in the backup")]
    UnknownParentReference { key: String, parent_id: i64 },

    #[error("backup item hierarchy contains a cycle at {0}")]
    BackupParentCycle(String),

    #[error("due date must be YYYY-MM-DD: {0}")]
    InvalidDueDate(String),

    #[error("source and target boards are the same")]
    SameBoardTransfer,

    #[error("target board {0} is archived; unarchive it first")]
    BoardArchived(String),

    #[error("item {0} is archived; unarchive it first")]
    ItemArchived(String),

    #[error("item {0} cannot depend on itself")]
    DependencySelf(String),

    #[error("dependency would create a cycle: {0} already depends on {1}")]
    DependencyCycle(String, String),

    #[error("{0} is not blocked by {1}")]
    DependencyNotFound(String, String),

    #[error("backup dependency references an unknown item: {0}")]
    UnknownDependencyItem(String),

    #[error("backup follow-up references an unknown item: {0}")]
    UnknownFollowUpItem(String),

    #[error("backup follow-up #{0} does not say which item was made of it, or should not")]
    InconsistentFollowUp(i64),

    #[error("duplicate dependency in backup: {0} -> {1}")]
    DuplicateDependency(String, String),

    #[error("no active sprint on board {0}")]
    NoActiveSprint(i64),

    #[error("an active sprint already exists: {0}")]
    ActiveSprintExists(String),

    #[error("sprint length must be 1..={max} days (a Scrum sprint lasts one month or less), got {0}", max = MAX_SPRINT_DAYS)]
    InvalidSprintDays(u32),

    #[error("invalid dates on sprint {0}")]
    InvalidSprintDates(String),

    #[error("sprint not found: {0}")]
    SprintNotFound(String),

    #[error("sprint {0} is closed and cannot be edited")]
    SprintClosed(String),

    #[error("sprint {0} is cancelled and cannot be edited")]
    SprintCancelled(String),

    #[error("sprint {0} is {1}, not planned")]
    SprintNotPlanned(String, SprintState),

    #[error("a sprint named {0} already exists")]
    SprintNameExists(String),

    #[error("sprint name must not be empty")]
    EmptySprintName,

    #[error("a sprint plan must contain at least one item")]
    EmptySprintPlan,
}
