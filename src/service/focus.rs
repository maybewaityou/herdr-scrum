//! Jumping in Herdr to where an item is being worked on.

use std::path::Path;

use serde::Serialize;

use super::boot::waiting_agent;
use super::herdr_runs::recognize;
use super::sessions::has_ended;
use super::start::{item_label, worktree_branch};
use super::workspaces::{OPENING_LIMIT, hold_workspaces, repository_workspace};
use crate::config::session_name;
use crate::domain::dispatch::{Dispatch, ReceivedStep};
use crate::domain::{
    AgentRole, Board, FinalizeState, Item, ItemFinalize, ItemReview, JoinedBoard, Message, Status,
};
use crate::herdr::client::HerdrError;
use crate::herdr::{Herdr, WorktreeEntry};
use crate::store::{Store, StoreError};

/// A Board Copy of another Machine's board, as this computer shows it.
pub struct CopyHere<'a> {
    /// The database of this computer.
    pub local: &'a mut Store,
    /// The Joined Board whose copy is on the screen.
    pub joined: &'a JoinedBoard,
}

impl CopyHere<'_> {
    /// Whether the Machine with this id is this computer.
    fn is_here(&self, machine_id: &str) -> Result<bool, StoreError> {
        let hub = self.local.hub()?;
        Ok(hub.is_some_and(|hub| !hub.machine_id.is_empty() && hub.machine_id == machine_id))
    }

    /// The board and item of this computer that belong to the Dispatch `dispatch`, if it reached
    /// this computer and it is still for it.
    fn item_of(&self, key: &str, dispatch: &Dispatch) -> Result<Option<(Board, Item)>, StoreError> {
        let Some(board) = self.local.board_by_id(self.joined.board_id)? else {
            return Ok(None);
        };
        let Some(item) = self.local.get_item(board.id, key)? else {
            return Ok(None);
        };
        if let Some(received) = self.local.received_dispatch(item.id)?
            && (received.id != dispatch.id || received.step.is_over())
        {
            return Ok(None);
        }
        Ok(Some((board, item)))
    }
}

fn agent_named(agent: &str) -> Option<String> {
    let agent = agent.trim();
    (!agent.is_empty()).then(|| agent.to_string())
}

/// Where the jump went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Focused {
    pub key: String,
    #[serde(flatten)]
    pub place: Place,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "place", content = "target", rename_all = "snake_case")]
pub enum Place {
    Agent(String),
    Tab(String),
    Workspace(String),
    /// Path of a worktree that had no open workspace until now.
    Worktree(String),
}

impl Focused {
    pub fn message(&self) -> Message {
        let key = self.key.clone();
        match &self.place {
            Place::Agent(agent) => Message::new("focused agent {} of {}", [agent.clone(), key]),
            Place::Tab(_) => Message::new("{}: its agent is not running; focused its tab", [key]),
            Place::Workspace(_) => {
                Message::new("{}: its agent is not running; focused its workspace", [key])
            }
            Place::Worktree(_) => {
                Message::new("{}: its agent is not running; reopened its worktree", [key])
            }
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum FocusError {
    #[error("{}", .0.message())]
    Nowhere(Nowhere),

    #[error(transparent)]
    Store(#[from] StoreError),

    #[error(transparent)]
    Herdr(#[from] HerdrError),

    #[error("{0:#}")]
    Other(#[from] anyhow::Error),
}

impl From<Nowhere> for FocusError {
    fn from(reason: Nowhere) -> Self {
        Self::Nowhere(reason)
    }
}

/// Why there is no place to jump to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Nowhere {
    NotStarted {
        key: String,
    },
    Merged {
        key: String,
        base: String,
    },
    Unlinked {
        key: String,
    },
    Closed {
        key: String,
    },
    /// Its ids lead to somebody else here.
    InAnotherSession {
        key: String,
        session: String,
    },
    /// Everything that it had was in a Herdr session that no longer exists, and it has no
    /// worktree.
    SessionEnded {
        key: String,
        session: String,
    },
    /// Its agent works on another Machine.
    AtMachine {
        key: String,
        machine: String,
        /// Nobody knows its name any more if the item was unlinked.
        agent: Option<String>,
    },
    /// Its agent is about to start on another Machine.
    OnItsWay {
        key: String,
        machine: String,
    },
}

impl Nowhere {
    /// Whether that is because another Machine has the agent, which can be
    /// [asked](super::focus_elsewhere) to show it.
    pub fn is_elsewhere(&self) -> bool {
        matches!(self, Self::AtMachine { .. } | Self::OnItsWay { .. })
    }

    /// Kept short: the TUI has one line for it.
    pub fn message(&self) -> Message {
        match self {
            Self::NotStarted { key } => Message::new("{} has not been started yet", [key.clone()]),
            Self::Merged { key, base } => Message::new(
                "{} is merged into {}; its worktree is gone",
                [key.clone(), base.clone()],
            ),
            Self::Unlinked { key } => {
                Message::new("{} has no agent, workspace or worktree", [key.clone()])
            }
            Self::Closed { key } => {
                Message::new("{}: its agent, tab and workspace are closed", [key.clone()])
            }
            Self::InAnotherSession { key, session } => Message::new(
                "{} is worked on in the Herdr session {}",
                [key.clone(), session.clone()],
            ),
            Self::SessionEnded { key, session } => Message::new(
                "{}: its Herdr session {} has ended, and it has no worktree",
                [key.clone(), session.clone()],
            ),
            Self::AtMachine {
                key,
                machine,
                agent: Some(agent),
            } => Message::new(
                "the agent of {} is on {}; run `herdr agent focus {}` there",
                [key.clone(), machine.clone(), agent.clone()],
            ),
            Self::AtMachine {
                key,
                machine,
                agent: None,
            } => Message::new("the agent of {} is on {}", [key.clone(), machine.clone()]),
            Self::OnItsWay { key, machine } => Message::new(
                "{} has been dispatched to {}, where its agent has not started yet",
                [key.clone(), machine.clone()],
            ),
        }
    }
}

/// The surfaces recorded for whoever works on an item.
pub(super) struct Seat {
    /// What `herdr agent focus` accepts: a name, or the pane the agent is in.
    pub(super) agent: Option<String>,
    tab: Option<String>,
    workspace: Option<String>,
    /// The socket of the Herdr session they are in, if that is another one.
    pub(super) elsewhere: Option<String>,
    /// The Main Machine has dispatched the item to this computer, and nobody has begun to start
    /// its agent. Whoever is still there has worked on it before, or has waited for the human, and
    /// will be closed.
    pub(super) is_before_start: bool,
}

impl Seat {
    /// The one that is Waiting for Approval, if the item is in Review. Otherwise the Finalizer or
    /// Reviewer while its round is under way, or else the Developer Agent. Only that one can be
    /// on another Machine.
    pub(super) fn of(store: &Store, item: &Item) -> Result<Self, FocusError> {
        let waiting = item.agent_wait().map(|wait| wait.role);
        let is_wanted = |role| waiting.is_none_or(|waiting| waiting == role);
        let finalize = store.current_finalize(item.id)?;
        let finalize = finalize.filter(|_| is_wanted(AgentRole::Finalizer));
        if let Some(finalize) = finalize.filter(ItemFinalize::is_pending) {
            return Ok(Self {
                agent: Some(finalize.agent),
                tab: finalize.tab_id,
                workspace: finalize.workspace_id,
                elsewhere: store.other_session_of_finalize(finalize.id)?,
                is_before_start: false,
            });
        }
        let review = store.current_review(item.id)?;
        let review = review.filter(|_| is_wanted(AgentRole::Reviewer));
        if let Some(review) = review.filter(ItemReview::is_pending) {
            return Ok(Self {
                agent: Some(review.reviewer_agent),
                tab: review.reviewer_tab,
                workspace: review.reviewer_workspace,
                elsewhere: store.other_session_of_review(review.id)?,
                is_before_start: false,
            });
        }
        if let Some(dispatch) = store.open_dispatch(item.id)? {
            return Err(away(item, dispatch).into());
        }
        let received = store.received_dispatch(item.id)?;
        if received.is_some_and(|received| received.step == ReceivedStep::Waiting) {
            // A link is from before: the new agent gets its own together with the next step.
            let turn = store.queued_start(item)?;
            let has_begun = turn.is_some_and(|turn| turn.is_starting());
            return Ok(Self {
                agent: None,
                tab: None,
                workspace: None,
                elsewhere: None,
                is_before_start: !has_begun || item.linked_to().is_some(),
            });
        }
        Ok(Self {
            agent: item.agent_name.clone().or_else(|| item.pane_id.clone()),
            tab: item.tab_id.clone(),
            workspace: item.workspace_id.clone(),
            elsewhere: store.other_session_of_item(item.id)?,
            is_before_start: false,
        })
    }

    fn is_empty(&self) -> bool {
        self.agent.is_none() && self.tab.is_none() && self.workspace.is_none()
    }

    /// Whether the recorded ids can still be those of this item.
    ///
    /// After a restart Herdr gives the id of a closed workspace to a new one,
    /// and its tabs count from 1 again. An item with a worktree works in the
    /// workspace of that worktree or in the board's shared one; anywhere else
    /// may be another item by now.
    fn is_current(&self, worktree: Option<&WorktreeEntry>, shared: Option<&str>) -> bool {
        match (self.workspace.as_deref(), worktree) {
            (Some(workspace), Some(worktree)) => {
                worktree.open_workspace_id.as_deref() == Some(workspace)
                    || shared == Some(workspace)
            }
            _ => true,
        }
    }
}

/// Why there is no jump to the agent of an item that is at another Machine.
fn away(item: &Item, dispatch: Dispatch) -> Nowhere {
    let key = item.key.clone();
    if dispatch.is_starting() {
        let machine = dispatch.machine;
        return Nowhere::OnItsWay { key, machine };
    }
    Nowhere::AtMachine {
        key,
        machine: dispatch.machine,
        agent: item.agent_name.clone(),
    }
}

/// Focus the agent that works on `key`. If it is not running, focus the tab or
/// workspace it was in, or else the item's worktree, reopened if necessary. If its Herdr
/// session has ended, only the worktree is left.
///
/// With `copy`, `store` is the Board Copy of another Machine's board, and `copy` says what
/// this computer has of the Joined Board.
pub fn focus_item(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    key: &str,
    copy: Option<CopyHere<'_>>,
) -> Result<Focused, FocusError> {
    // Nothing happens for a copy, whose ids are not used here.
    recognize(store, herdr)?;
    let item = store
        .get_item(board.id, key)?
        .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
    if let Some(copy) = copy {
        return focus_on_copy(store, herdr, &item, copy);
    }
    let seat = Seat::of(store, &item)?;
    focus_here(store, herdr, board, &item, seat)
}

/// Focus from a Board Copy. Everything that happened here is either on another Machine, whose
/// Herdr ids must not be used here, or a Dispatch that this computer received.
fn focus_on_copy(
    store: &Store,
    herdr: &Herdr,
    item: &Item,
    copy: CopyHere<'_>,
) -> Result<Focused, FocusError> {
    let main_machine = copy.joined.main_machine.clone();
    let waiting = item.agent_wait().map(|wait| wait.role);
    let is_wanted = |role| waiting.is_none_or(|waiting| waiting == role);
    let finalize = store.current_finalize(item.id)?;
    let finalize = finalize.filter(|_| is_wanted(AgentRole::Finalizer));
    if let Some(finalize) = finalize.filter(ItemFinalize::is_pending) {
        return Err(Nowhere::AtMachine {
            key: item.key.clone(),
            machine: main_machine,
            agent: agent_named(&finalize.agent),
        }
        .into());
    }
    let review = store.current_review(item.id)?;
    let review = review.filter(|_| is_wanted(AgentRole::Reviewer));
    if let Some(review) = review.filter(ItemReview::is_pending) {
        return Err(Nowhere::AtMachine {
            key: item.key.clone(),
            machine: main_machine,
            agent: agent_named(&review.reviewer_agent),
        }
        .into());
    }
    if let Some(dispatch) = store.open_dispatch(item.id)? {
        let is_here = copy.is_here(&dispatch.machine_id)?;
        if is_here {
            recognize(copy.local, herdr)?;
        }
        if is_here && let Some((local_board, local_item)) = copy.item_of(&item.key, &dispatch)? {
            let starting = dispatch.is_starting();
            let seat = Seat::of(copy.local, &local_item)?;
            match focus_here(copy.local, herdr, &local_board, &local_item, seat) {
                Ok(focused) => return Ok(focused),
                Err(FocusError::Nowhere(reason))
                    if starting
                        && matches!(
                            reason,
                            Nowhere::NotStarted { .. } | Nowhere::Unlinked { .. }
                        ) => {}
                Err(error) => return Err(error),
            }
        }
        return Err(away(item, dispatch).into());
    }
    // Nothing is dispatched any more. What is linked to the item is of the Main Machine, or of
    // the one that has worked on it last.
    let seat = Seat {
        agent: item.agent_name.clone().or_else(|| item.pane_id.clone()),
        tab: item.tab_id.clone(),
        workspace: item.workspace_id.clone(),
        elsewhere: None,
        is_before_start: false,
    };
    if !seat.is_empty() {
        let machine = link_machine(store, item, &main_machine)?;
        return Err(Nowhere::AtMachine {
            key: item.key.clone(),
            machine,
            agent: seat.agent,
        }
        .into());
    }
    Err(nowhere(store, item, &seat)?.into())
}

/// The Machine that the agent of a link in a copy is on: the one that has worked on the item
/// last, if its Dispatch is over, or else the one that the item is assigned to. The Main Machine
/// if neither says another one.
fn link_machine(store: &Store, item: &Item, main_machine: &str) -> Result<String, StoreError> {
    if let Some(machine) = store.ended_dispatch(item)? {
        return Ok(machine);
    }
    if item.pane_id.is_none()
        && let Some(machine) = item.machine.clone()
    {
        return Ok(machine);
    }
    Ok(main_machine.to_string())
}

/// Focus on what is recorded in `store`, which is this computer's board.
fn focus_here(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    item: &Item,
    mut seat: Seat,
) -> Result<Focused, FocusError> {
    if seat.is_before_start {
        let key = item.key.clone();
        return Err(Nowhere::NotStarted { key }.into());
    }
    // Nothing goes on before that one has an answer.
    let waiting = waiting_agent(herdr, board, item).and_then(|agent| agent.name);
    let mut ended = None;
    if let Some(socket) = seat.elsewhere.take().filter(|_| !seat.is_empty()) {
        let session = session_name(&socket);
        if waiting.is_none() {
            if !has_ended(herdr, &socket) {
                let key = item.key.clone();
                return Err(Nowhere::InAnotherSession { key, session }.into());
            }
            ended = Some(session);
        }
        // Over here, all of them are somebody else's.
        (seat.agent, seat.tab, seat.workspace) = (None, None, None);
    }
    if waiting.is_some() {
        seat.agent = waiting;
    }
    let focused = |place| {
        Ok(Focused {
            key: item.key.clone(),
            place,
        })
    };

    if let Some(agent) = &seat.agent
        && reached(herdr.agent_focus(agent))?
    {
        return focused(Place::Agent(agent.clone()));
    }

    // A failure to list worktrees must not keep the user from an open tab.
    let listed = item_worktree(herdr, board, item);
    let worktree = listed.as_ref().ok().and_then(Option::as_ref);
    // A start may have bound the board to its workspace after `board` was read.
    let shared = store
        .board_by_id(board.id)?
        .and_then(|board| board.workspace_id);
    if seat.is_current(worktree, shared.as_deref()) {
        if let Some(tab) = &seat.tab
            && reached(herdr.tab_focus(tab))?
        {
            return focused(Place::Tab(tab.clone()));
        }
        if let Some(workspace) = &seat.workspace
            && reached(herdr.workspace_focus(workspace))?
        {
            return focused(Place::Workspace(workspace.clone()));
        }
    }

    if let Some(worktree) = worktree {
        if let Some(workspace) = &worktree.open_workspace_id
            && reached(herdr.workspace_focus(workspace))?
        {
            return focused(Place::Workspace(workspace.clone()));
        }
        if let Some(repo) = &board.repo_root {
            reopen(store, herdr, board, item, Path::new(repo), &worktree.path)?;
            return focused(Place::Worktree(worktree.path.clone()));
        }
    }
    listed?;
    if let Some(session) = ended {
        let key = item.key.clone();
        return Err(Nowhere::SessionEnded { key, session }.into());
    }
    Err(nowhere(store, item, &seat)?.into())
}

/// Open the workspace of an item's worktree again, and take the human there.
fn reopen(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    item: &Item,
    repo: &Path,
    path: &str,
) -> anyhow::Result<()> {
    let _opening = hold_workspaces(store, OPENING_LIMIT)?;
    let listed = herdr.worktree_list(repo)?;
    let place = repository_workspace(store, herdr, board, repo, &listed)?;
    herdr.worktree_open(place.parent(repo), path, &item_label(item), true)?;
    Ok(())
}

/// `false` when what should have the focus no longer exists.
fn reached(result: Result<(), HerdrError>) -> Result<bool, HerdrError> {
    match result {
        Ok(()) => Ok(true),
        Err(error) if error.is_not_found() => Ok(false),
        Err(error) => Err(error),
    }
}

fn item_worktree(
    herdr: &Herdr,
    board: &Board,
    item: &Item,
) -> Result<Option<WorktreeEntry>, HerdrError> {
    let Some(repo) = board.repo_root.as_deref().map(Path::new) else {
        return Ok(None);
    };
    if !repo.is_dir() {
        return Ok(None);
    }
    let branch = worktree_branch(board, item);
    match herdr.worktree_list(repo) {
        Ok(listed) => Ok(listed.worktrees.into_iter().find(|worktree| {
            worktree.branch.as_deref() == Some(branch.as_str())
                && worktree.is_linked_worktree
                && !worktree.is_prunable
        })),
        Err(error) if error.is_not_git() => Ok(None),
        Err(error) => Err(error),
    }
}

fn nowhere(store: &Store, item: &Item, seat: &Seat) -> Result<Nowhere, StoreError> {
    let key = item.key.clone();
    if !seat.is_empty() {
        return Ok(Nowhere::Closed { key });
    }
    if matches!(item.status, Status::Backlog | Status::Ready) {
        return Ok(Nowhere::NotStarted { key });
    }
    // Without a branch there was nothing to merge.
    let merged = store
        .current_finalize(item.id)?
        .filter(|round| item.status == Status::Done && round.state == FinalizeState::Completed)
        .filter(|round| round.head_ref.is_some())
        .and_then(|round| round.base_ref);
    Ok(match merged {
        Some(base) => Nowhere::Merged { key, base },
        None => Nowhere::Unlinked { key },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::fs;
    use std::path::PathBuf;

    use crate::config::TEST_HERDR_BIN;
    use crate::domain::dispatch::{DispatchEnd, NewDispatch, StartPayload, StopReason};
    use crate::domain::{Incoming, ItemKind, Machine, NewItem};
    use crate::service::joined_boards::main_machine_link;
    use crate::store::{NewFinalize, NewJoin, NewReview};
    use crate::test_dispatch::TestDispatch;
    use crate::test_fake::write_fake;

    #[test]
    fn a_message_reads_as_english_until_it_is_translated() {
        let merged = Nowhere::Merged {
            key: "S-1".to_string(),
            base: "main".to_string(),
        };
        assert_eq!(
            merged.message().to_string(),
            "S-1 is merged into main; its worktree is gone"
        );
    }

    fn machines() -> Vec<Machine> {
        ["mac", "mini", "air"]
            .into_iter()
            .map(|name| Machine {
                id: format!("m_{name}"),
                name: name.to_string(),
                online: true,
                ..Machine::default()
            })
            .collect()
    }

    fn connected(name: &str) -> Store {
        let mut store = Store::open_in_memory().expect("store");
        store
            .connect_hub(&format!("m_{name}"), name, name == "mac", &machines())
            .expect("connect");
        store
    }

    /// The board `demo` of `mac`, and `mini` which has joined it.
    struct Pair {
        mac: Store,
        mac_board: Board,
        mini: Store,
        joined: JoinedBoard,
        repo: tempfile::TempDir,
    }

    impl Pair {
        fn new() -> Self {
            let repo = tempfile::tempdir().expect("tempdir");
            let mut mac = connected("mac");
            let mac_board = mac
                .get_or_create_board("demo", "Demo", Some(repo.path()))
                .expect("board");
            mac.share_board(mac_board.id, "b_1").expect("share");
            let mut mini = connected("mini");
            let joined = mini
                .join_board(
                    None,
                    repo.path(),
                    NewJoin {
                        hub_id: "b_1",
                        slug: "demo",
                        name: "Demo",
                        main_machine_id: "m_mac",
                        main_machine: "mac",
                    },
                )
                .expect("join");
            Self {
                mac,
                mac_board,
                mini,
                joined,
                repo,
            }
        }

        /// The Board Copy of `mac`'s board as `mini` shows it.
        fn copy(&self) -> (Store, Board) {
            let copy = self.mac.copy_of_board(self.mac_board.id).expect("copy");
            let mut store = Store::open_copy(&copy.database).expect("open copy");
            let link = main_machine_link(&self.mini, &self.joined)
                .expect("link")
                .expect("connected");
            store.show_machines(&link).expect("machines");
            let board = store.list_boards().expect("boards").remove(0);
            (store, board)
        }

        fn here(&mut self) -> CopyHere<'_> {
            CopyHere {
                local: &mut self.mini,
                joined: &self.joined,
            }
        }
    }

    fn new_item(title: &str) -> NewItem {
        NewItem {
            kind: ItemKind::Task,
            title: title.to_string(),
            description: None,
            acceptance: None,
            priority: 3,
            points: None,
            difficulty: None,
            labels: Vec::new(),
            external_ref: None,
            workspace_id: None,
            pane_id: None,
            tab_id: None,
            agent_name: None,
            due_on: None,
            estimate_minutes: None,
            spent_minutes: None,
            goal_item: false,
            machine: None,
        }
    }

    fn ready_item(store: &mut Store, board_id: i64, title: &str) -> String {
        let item = store
            .create_item(board_id, &new_item(title), None)
            .expect("item");
        store
            .move_item(board_id, &item.key, Status::Ready)
            .expect("ready");
        item.key
    }

    fn start_of(key: &str) -> StartPayload {
        let dispatch = TestDispatch {
            key: key.to_string(),
            ..TestDispatch::default()
        };
        serde_json::from_value(dispatch.start()).expect("a start")
    }

    fn dispatch(store: &mut Store, board_id: i64, key: &str, machine: &str) -> Dispatch {
        let start = start_of(key);
        store
            .in_one_transaction(|handling| {
                let dispatch = handling.dispatch(NewDispatch {
                    board_id,
                    machine,
                    start: &start,
                    file: None,
                    replaces: None,
                    turn: None,
                })?;
                handling.record_dispatch(&dispatch, &start)?;
                Ok(dispatch)
            })
            .expect("dispatch")
    }

    /// The `start` message of `dispatch` has come to `mini`, which now has the item on its own
    /// board.
    fn receive(mini: &mut Store, joined: &JoinedBoard, dispatch: &Dispatch, key: &str) {
        let start = start_of(key);
        let message = Incoming {
            id: dispatch.id.clone(),
            board: joined.hub_id.clone(),
            from: joined.main_machine_id.clone(),
            kind: "start".to_string(),
            sent_at: "2026-12-31T00:00:00Z".to_string(),
            payload: serde_json::to_value(start).expect("json"),
            ..Incoming::default()
        };
        mini.in_one_transaction(|handling| {
            let received = handling.receive_start(&message)?.expect("understood");
            assert_eq!(received.id, dispatch.id);
            handling.have_started(joined.board_id, &received)
        })
        .expect("receive");
    }

    struct FakeHerdr {
        _dir: tempfile::TempDir,
        log: PathBuf,
    }

    impl FakeHerdr {
        /// A Herdr that still has these agents, tabs and workspaces, and knows these worktrees.
        /// Everything else is not found, so the jump goes one step further.
        fn new(
            agents: &[&str],
            tabs: &[&str],
            workspaces: &[&str],
            worktrees: &str,
        ) -> (Self, Herdr) {
            let dir = tempfile::tempdir().expect("tempdir");
            let log = dir.path().join("calls");
            let worktrees_file = dir.path().join("worktrees.json");
            let worktrees = if worktrees.is_empty() {
                r#"{"result":{"type":"worktree_list","worktrees":[]}}"#
            } else {
                worktrees
            };
            fs::write(&worktrees_file, worktrees).expect("write worktrees");
            let pattern = |values: &[&str]| {
                if values.is_empty() {
                    "'__none__'".to_string()
                } else {
                    values
                        .iter()
                        .map(|value| format!("'{value}'"))
                        .collect::<Vec<_>>()
                        .join("|")
                }
            };
            let agents_file = dir.path().join("agents.json");
            fs::write(&agents_file, r#"{"result":{"agents":[]}}"#).expect("write agents");
            let agents_path = agents_file.display();
            let log_path = log.display();
            let worktrees_path = worktrees_file.display();
            let script = format!(
                r#"#!/bin/sh
echo "$*" >> '{log_path}'
case "$1 $2" in
  "agent list") cat '{agents_path}' ;;
  "agent focus")
    case "$3" in
      {agents}) echo '{{"result":{{}}}}' ;;
      *) echo '{{"error":{{"code":"agent_not_found","message":"agent target $3 not found"}}}}' >&2; exit 1 ;;
    esac ;;
  "tab focus")
    case "$3" in
      {tabs}) echo '{{"result":{{}}}}' ;;
      *) echo '{{"error":{{"code":"tab_not_found","message":"tab $3 not found"}}}}' >&2; exit 1 ;;
    esac ;;
  "workspace focus")
    case "$3" in
      {workspaces}) echo '{{"result":{{}}}}' ;;
      *) echo '{{"error":{{"code":"workspace_not_found","message":"workspace $3 not found"}}}}' >&2; exit 1 ;;
    esac ;;
  "workspace list") echo '{{"result":{{"workspaces":[]}}}}' ;;
  "worktree list") cat '{worktrees_path}' ;;
  "worktree open") echo '{{"result":{{}}}}' ;;
  *) echo '{{"error":{{"code":"unexpected","message":"unexpected $*"}}}}' >&2; exit 1 ;;
esac
"#,
                agents = pattern(agents),
                tabs = pattern(tabs),
                workspaces = pattern(workspaces),
            );
            let path = dir.path().join("herdr");
            write_fake(&path, script);
            TEST_HERDR_BIN.set(path.to_string_lossy().into_owned());
            let herdr = Herdr::new();
            (Self { _dir: dir, log }, herdr)
        }

        /// An agent with this name waits for the human before it takes its brief for `item`.
        fn has_waiting(&self, name: &str, board: &Board, item: &str) {
            let agents = serde_json::json!({ "result": { "agents": [{
                "name": name, "pane_id": "w3:p1", "agent_status": "blocked",
                "tokens": { "scrum_waiting": format!("{}/{item}", board.slug) },
            }] } });
            fs::write(self._dir.path().join("agents.json"), agents.to_string()).expect("write");
        }

        /// What was to get the focus.
        fn focused(&self) -> Vec<String> {
            let mut calls = self.calls();
            calls.retain(|call| call.contains("focus"));
            calls
        }

        fn calls(&self) -> Vec<String> {
            fs::read_to_string(&self.log)
                .unwrap_or_default()
                .lines()
                .map(str::to_string)
                .collect()
        }
    }

    fn nowhere(error: FocusError) -> Nowhere {
        match error {
            FocusError::Nowhere(reason) => reason,
            other => panic!("expected nowhere: {other:?}"),
        }
    }

    /// A Dispatch to this computer is followed with the item of this computer, even though the
    /// copy knows neither its tab nor its workspace here.
    #[test]
    fn a_dispatch_to_this_computer_is_followed_from_the_copy() {
        let mut pair = Pair::new();
        let key = ready_item(&mut pair.mac, pair.mac_board.id, "work");
        let dispatch = dispatch(&mut pair.mac, pair.mac_board.id, &key, "mini");
        pair.mac
            .in_one_transaction(|handling| handling.agent_has_started(&dispatch, "mini-dev"))
            .expect("started");
        receive(&mut pair.mini, &pair.joined, &dispatch, &key);
        pair.mini
            .start_item_link(
                pair.joined.board_id,
                &key,
                "w2",
                "w2:p1",
                Some("w2:t1"),
                "mini-dev",
            )
            .expect("link here");
        let (mut copy, board) = pair.copy();

        let (fake, herdr) = FakeHerdr::new(&["mini-dev"], &["w2:t1"], &["w2"], "");
        let focused =
            focus_item(&mut copy, &herdr, &board, &key, Some(pair.here())).expect("focus");
        assert_eq!(
            focused,
            Focused {
                key: key.clone(),
                place: Place::Agent("mini-dev".to_string()),
            }
        );
        assert!(fake.calls().contains(&"agent focus mini-dev".to_string()));

        // The agent has exited, so the tab is next.
        let (_fake, herdr) = FakeHerdr::new(&[], &["w2:t1"], &["w2"], "");
        let focused =
            focus_item(&mut copy, &herdr, &board, &key, Some(pair.here())).expect("focus tab");
        assert_eq!(focused.place, Place::Tab("w2:t1".to_string()));

        // Then its workspace.
        let (_fake, herdr) = FakeHerdr::new(&[], &[], &["w2"], "");
        let focused = focus_item(&mut copy, &herdr, &board, &key, Some(pair.here()))
            .expect("focus workspace");
        assert_eq!(focused.place, Place::Workspace("w2".to_string()));

        // Then the worktree, which is opened again.
        let branch = start_of(&key).branch;
        let worktrees = format!(
            r#"{{"result":{{"type":"worktree_list",
                "source":{{"source_workspace_id":"w1"}},"worktrees":[
                {{"path":"/tmp/wt","branch":"{branch}","open_workspace_id":null,
                  "is_linked_worktree":true,"is_prunable":false}}]}}}}"#
        );
        let (fake, herdr) = FakeHerdr::new(&[], &[], &[], &worktrees);
        let focused =
            focus_item(&mut copy, &herdr, &board, &key, Some(pair.here())).expect("focus worktree");
        assert_eq!(focused.place, Place::Worktree("/tmp/wt".to_string()));
        let last = fake.calls().pop().expect("a call");
        assert!(last.starts_with("worktree open "), "{last}");
        assert!(last.contains("--path /tmp/wt"), "{last}");
        assert!(last.contains("--focus"), "{last}");
        assert!(
            pair.repo.path().is_dir(),
            "the board of this computer has its repository"
        );
    }

    /// The pane, tab and workspace of the Main Machine happen to exist here as well, with an
    /// agent of the same name. Focus must not go there.
    #[test]
    fn work_on_the_main_machine_does_not_jump_to_its_ids_here() {
        let mut pair = Pair::new();
        let key = ready_item(&mut pair.mac, pair.mac_board.id, "main work");
        pair.mac
            .start_item_link(
                pair.mac_board.id,
                &key,
                "w1",
                "w1:p1",
                Some("w1:t1"),
                "main-dev",
            )
            .expect("start on mac");
        let (mut copy, board) = pair.copy();

        // Here they exist too: mini's Herdr would answer `agent focus main-dev`, `tab focus
        // w1:t1` and `workspace focus w1` with success.
        let (fake, herdr) = FakeHerdr::new(&["main-dev"], &["w1:t1"], &["w1"], "");
        let refused = nowhere(
            focus_item(&mut copy, &herdr, &board, &key, Some(pair.here())).expect_err("nowhere"),
        );
        assert_eq!(
            refused,
            Nowhere::AtMachine {
                key: key.clone(),
                machine: "mac".to_string(),
                agent: Some("main-dev".to_string()),
            }
        );
        assert_eq!(fake.calls(), [""; 0], "Herdr here is not asked at all");
    }

    /// Review and finalize belong to the Main Machine, whose Reviewer and Finalizer ids are its
    /// own.
    #[test]
    fn review_and_finalize_on_the_main_machine_are_found_by_machine() {
        let mut pair = Pair::new();
        let review_key = ready_item(&mut pair.mac, pair.mac_board.id, "review");
        pair.mac
            .start_item_link(
                pair.mac_board.id,
                &review_key,
                "w1",
                "w1:p1",
                Some("w1:t1"),
                "dev",
            )
            .expect("start");
        pair.mac
            .move_item(pair.mac_board.id, &review_key, Status::Review)
            .expect("review");
        pair.mac
            .start_review(NewReview {
                board_id: pair.mac_board.id,
                key: &review_key,
                reviewer_agent: "review-dev",
                agent_kind: "claude",
                instead_of: None,
                reviewer_pane: Some("w5:p1"),
                reviewer_workspace: Some("w5"),
                reviewer_tab: Some("w5:t1"),
                token: "token-1",
                base_ref: Some("main"),
                head_ref: None,
                commit: None,
                auto_review: None,
                settled: &[],
            })
            .expect("reviewer");

        let finalize_key = ready_item(&mut pair.mac, pair.mac_board.id, "merge");
        pair.mac
            .start_item_link(
                pair.mac_board.id,
                &finalize_key,
                "w2",
                "w2:p1",
                Some("w2:t1"),
                "dev",
            )
            .expect("start");
        pair.mac
            .move_item(pair.mac_board.id, &finalize_key, Status::Review)
            .expect("review");
        pair.mac
            .start_finalize(NewFinalize {
                board_id: pair.mac_board.id,
                key: &finalize_key,
                queued: None,
                agent: "final-dev",
                pane_id: Some("w6:p1"),
                workspace_id: Some("w6"),
                tab_id: Some("w6:t1"),
                token: "token-2",
                base_ref: Some("main"),
                head_ref: None,
                worktree_path: None,
                source_checkout: None,
                auto_review: None,
                ahead: None,
            })
            .expect("finalizer");

        let (mut copy, board) = pair.copy();
        let (fake, herdr) = FakeHerdr::new(
            &["review-dev", "final-dev"],
            &["w5:t1", "w6:t1"],
            &["w5", "w6"],
            "",
        );
        for (key, agent) in [(&review_key, "review-dev"), (&finalize_key, "final-dev")] {
            let refused = nowhere(
                focus_item(&mut copy, &herdr, &board, key, Some(pair.here())).expect_err("nowhere"),
            );
            assert_eq!(
                refused,
                Nowhere::AtMachine {
                    key: key.clone(),
                    machine: "mac".to_string(),
                    agent: Some(agent.to_string()),
                },
                "{key}"
            );
        }
        assert_eq!(fake.calls(), [""; 0], "Herdr here is not asked at all");
    }

    /// A third Machine is where its Dispatch says, and one that is still starting is on its way.
    #[test]
    fn a_dispatch_to_another_machine_says_which_one() {
        let mut pair = Pair::new();
        let away_key = ready_item(&mut pair.mac, pair.mac_board.id, "away");
        let away = dispatch(&mut pair.mac, pair.mac_board.id, &away_key, "air");
        pair.mac
            .in_one_transaction(|handling| handling.agent_has_started(&away, "air-dev"))
            .expect("started");
        let starting_key = ready_item(&mut pair.mac, pair.mac_board.id, "starting");
        dispatch(&mut pair.mac, pair.mac_board.id, &starting_key, "air");
        let (mut copy, board) = pair.copy();
        let (fake, herdr) = FakeHerdr::new(&["air-dev"], &["w1:t1"], &["w1"], "");

        let refused = nowhere(
            focus_item(&mut copy, &herdr, &board, &away_key, Some(pair.here())).expect_err("away"),
        );
        assert_eq!(
            refused,
            Nowhere::AtMachine {
                key: away_key.clone(),
                machine: "air".to_string(),
                agent: Some("air-dev".to_string()),
            }
        );
        let refused = nowhere(
            focus_item(&mut copy, &herdr, &board, &starting_key, Some(pair.here()))
                .expect_err("on its way"),
        );
        assert_eq!(
            refused,
            Nowhere::OnItsWay {
                key: starting_key.clone(),
                machine: "air".to_string(),
            }
        );
        assert_eq!(fake.calls(), [""; 0]);
    }

    /// The Main Machine has not heard that the agent here has started yet.
    #[test]
    fn a_dispatch_still_on_its_way_to_this_computer_is_on_its_way() {
        let mut pair = Pair::new();
        let key = ready_item(&mut pair.mac, pair.mac_board.id, "coming");
        let dispatch = dispatch(&mut pair.mac, pair.mac_board.id, &key, "mini");
        receive(&mut pair.mini, &pair.joined, &dispatch, &key);
        let (mut copy, board) = pair.copy();
        let (fake, herdr) = FakeHerdr::new(&[], &[], &[], "");
        let refused = nowhere(
            focus_item(&mut copy, &herdr, &board, &key, Some(pair.here())).expect_err("on its way"),
        );
        assert_eq!(
            refused,
            Nowhere::OnItsWay {
                key: key.clone(),
                machine: "mini".to_string(),
            }
        );
        assert!(
            fake.calls().iter().all(|call| !call.contains("focus")),
            "{:?}",
            fake.calls()
        );
    }

    /// The item was dispatched to this computer once more, and the agent from before is still at
    /// work. It is closed as soon as the start gets to that, so nobody may be taken to it. The new
    /// one can be shown as soon as it waits for the human, which is before it has a link.
    #[test]
    fn what_an_earlier_dispatch_has_left_is_not_the_agent_of_the_new_one() {
        let mut pair = Pair::new();
        let key = ready_item(&mut pair.mac, pair.mac_board.id, "again");
        let first = dispatch(&mut pair.mac, pair.mac_board.id, &key, "mini");
        receive(&mut pair.mini, &pair.joined, &first, &key);
        let own = pair.joined.board_id;
        pair.mini
            .start_item_link(own, &key, "w2", "w2:p1", Some("w2:t1"), "earlier")
            .expect("link here");
        pair.mac
            .in_one_transaction(|handling| {
                handling.end_dispatch(&first.id, &DispatchEnd::Withdrawn)
            })
            .expect("end");
        let second = dispatch(&mut pair.mac, pair.mac_board.id, &key, "mini");
        receive(&mut pair.mini, &pair.joined, &second, &key);

        let own_board = pair.mini.board_by_id(own).expect("look up");
        let own_board = own_board.expect("the own board");
        let item = |mini: &Store| {
            let item = mini.get_item(own, &key).expect("look up");
            item.expect("the item")
        };
        let received = pair.mini.received_dispatch(item(&pair.mini).id);
        let received = received.expect("look up").expect("the second one");
        assert_eq!(
            (&received.id, received.step),
            (&second.id, ReceivedStep::Waiting)
        );
        assert_eq!(item(&pair.mini).agent_name.as_deref(), Some("earlier"));

        let branch = start_of(&key).branch;
        let worktrees = format!(
            r#"{{"result":{{"type":"worktree_list","worktrees":[
                {{"path":"/tmp/wt","branch":"{branch}","open_workspace_id":"w2",
                  "is_linked_worktree":true,"is_prunable":false}}]}}}}"#
        );
        let here = (&["earlier", "new"][..], &["w2:t1"][..], &["w2"][..]);
        let (fake, herdr) = FakeHerdr::new(here.0, here.1, here.2, &worktrees);
        let (mut copy, board) = pair.copy();
        let on_its_way = Nowhere::OnItsWay {
            key: key.clone(),
            machine: "mini".to_string(),
        };
        let mut focus =
            |pair: &mut Pair| focus_item(&mut copy, &herdr, &board, &key, Some(pair.here()));
        let refused = nowhere(focus(&mut pair).expect_err("a link from before"));
        assert_eq!(refused, on_its_way);
        // One that has waited for the human since the first time is from before as well.
        fake.has_waiting("earlier", &own_board, &key);
        for is_linked in [true, false] {
            if !is_linked {
                pair.mini.unlink_item(own, &key).expect("unlink");
            }
            let refused = nowhere(focus(&mut pair).expect_err("nobody has begun to start it"));
            assert_eq!(refused, on_its_way, "{is_linked}");
        }
        assert_eq!(fake.focused(), [""; 0]);

        let turn = pair.mini.queued_start(&item(&pair.mini)).expect("look up");
        let turn = turn.expect("it is in the queue").id;
        assert!(pair.mini.claim_start(own, turn, None, 0).expect("claim"));
        fake.has_waiting("new", &own_board, &key);
        let focused = focus(&mut pair).expect("focus");
        assert_eq!(focused.place, Place::Agent("new".to_string()));
        assert_eq!(fake.focused(), ["agent focus new"]);
    }

    /// A Dispatch that is over leaves the copy and the Main Machine saying the same.
    #[test]
    fn an_ended_dispatch_shows_the_same_on_the_copy_and_at_home() {
        for case in ["done", "cancelled", "taken back"] {
            let mut pair = Pair::new();
            let key = ready_item(&mut pair.mac, pair.mac_board.id, "away");
            let away = dispatch(&mut pair.mac, pair.mac_board.id, &key, "air");
            pair.mac
                .in_one_transaction(|handling| handling.agent_has_started(&away, "air-dev"))
                .expect("started");
            match case {
                "done" => {
                    for status in [Status::Review, Status::Done] {
                        pair.mac
                            .move_item(pair.mac_board.id, &key, status)
                            .expect("move");
                    }
                }
                "cancelled" => {
                    pair.mac
                        .move_item(pair.mac_board.id, &key, Status::Cancelled)
                        .expect("move");
                }
                _ => {
                    pair.mac
                        .take_back(pair.mac_board.id, std::slice::from_ref(&key))
                        .expect("take back");
                }
            }
            let (mut copy, board) = pair.copy();
            let (fake, herdr) = FakeHerdr::new(&[], &[], &[], "");
            let copied = focus_item(&mut copy, &herdr, &board, &key, Some(pair.here()))
                .expect_err("nowhere")
                .to_string();
            let home = focus_item(&mut pair.mac, &herdr, &pair.mac_board, &key, None)
                .expect_err("nowhere")
                .to_string();
            assert_eq!(copied, home, "{case}");
            assert_eq!(fake.focused(), [""; 0], "{case}");
        }
    }

    /// The link that the Main Machine recorded belongs to the Machine that has worked on the
    /// item, even if its Dispatch is over.
    #[test]
    fn an_ended_dispatch_names_the_machine_that_worked_on_the_item() {
        let mut pair = Pair::new();
        let key = ready_item(&mut pair.mac, pair.mac_board.id, "away");
        let away = dispatch(&mut pair.mac, pair.mac_board.id, &key, "air");
        pair.mac
            .in_one_transaction(|handling| handling.agent_has_started(&away, "air-dev"))
            .expect("started");
        pair.mac
            .in_one_transaction(|handling| {
                handling.end_dispatch(&away.id, &DispatchEnd::Stopped(StopReason::Done))
            })
            .expect("end");
        let (mut copy, board) = pair.copy();
        let (fake, herdr) = FakeHerdr::new(&[], &[], &[], "");
        let refused = nowhere(
            focus_item(&mut copy, &herdr, &board, &key, Some(pair.here())).expect_err("nowhere"),
        );
        assert_eq!(
            refused,
            Nowhere::AtMachine {
                key,
                machine: "air".to_string(),
                agent: Some("air-dev".to_string()),
            }
        );
        assert_eq!(fake.focused(), [""; 0]);
    }
}
