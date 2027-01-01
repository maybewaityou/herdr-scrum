//! Which Herdr workspace the tabs of an item are opened in, and when one closes.
//!
//! An item with a worktree has one workspace on this computer from its first step to its last:
//! that of the worktree. Only Herdr knows which one that is, since it gives the id of a closed
//! workspace to a new one. Before there is a worktree, a tab goes to the workspace of the
//! repository, which Herdr groups those of the worktrees with.
//!
//! If the repository has none, Herdr would open one by itself, and nobody could tell where it
//! comes from. So the board opens it first, under its own name, and closes it when nobody needs
//! it any more.

use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, anyhow};

use super::board_pane::{self, close_tab, close_workspace};
use super::file_lock::FileLock;
use super::leftovers::Leftovers;
use super::start::worktree_branch;
use super::worktree::hold_worktrees;
use crate::domain::{Board, Item};
use crate::herdr::{
    Herdr, Pane, TabInfo, Workspace, WorktreeEntry, WorktreeList, WorktreeParent, own_pane_id,
};
use crate::store::{Store, StoreError};

/// How long to wait for others that open a workspace. Each does no more than a few short calls.
pub(super) const OPENING_LIMIT: Duration = Duration::from_secs(60);

/// What the tab of a plain shell is called that keeps a workspace open.
const SHELL_TAB: &str = "shell";

/// How many lines of a pane to look at.
const LINES: u32 = 200;

/// Keep others, also other processes, from opening or closing a workspace until the lock is
/// dropped. `None` if there is nobody else.
///
/// Two at once would each open one for the same item. And one that is just being opened looks as
/// if nobody needed it.
pub(super) fn hold_workspaces(store: &Store, limit: Duration) -> anyhow::Result<Option<FileLock>> {
    // The directory of the repository is no good for that: whoever runs checks in there locks it.
    let path = store
        .path()
        .map(|path| path.with_extension("workspaces.lock"));
    let Some(file) = path.and_then(|path| File::create(path).ok()) else {
        return Ok(None);
    };
    match FileLock::exclusive_within(file, limit) {
        Ok(lock) => Ok(Some(lock)),
        Err(TryLockError::WouldBlock) => Err(anyhow!(
            "another process is still opening a Herdr workspace"
        )),
        // Not every file system has locks.
        Err(TryLockError::Error(_)) => Ok(None),
    }
}

/// A workspace to open something in.
pub(super) struct Place {
    pub workspace_id: String,
    /// The tab that it came with, if it was opened just now. Nobody uses that yet.
    pub root_tab: Option<RootTab>,
    /// Whether Herdr groups worktrees with it without being told.
    is_first: bool,
}

pub(super) struct RootTab {
    pub tab_id: String,
    pub pane_id: String,
}

impl Place {
    fn open(workspace_id: String) -> Self {
        Self {
            workspace_id,
            root_tab: None,
            is_first: false,
        }
    }

    /// What to group a worktree with, if this is the workspace of the repository `repo`.
    pub fn parent<'a>(&'a self, repo: &'a Path) -> WorktreeParent<'a> {
        if self.is_first {
            WorktreeParent::Repository(repo)
        } else {
            WorktreeParent::Workspace(&self.workspace_id)
        }
    }
}

/// The workspace of an item's worktree.
pub(super) enum OwnWorkspace {
    Open(String),
    Closed,
    /// Herdr takes one for it in which other items have tabs as well: an older version has opened
    /// the shared workspace of a board in this worktree. The worktree cannot get another one
    /// until that is closed.
    Occupied,
}

/// The worktree of an item, if its directory exists.
pub(super) fn worktree_of<'a>(
    listed: &'a WorktreeList,
    board: &Board,
    item: &Item,
) -> Option<&'a WorktreeEntry> {
    let branch = worktree_branch(board, item);
    listed.worktrees.iter().find(|worktree| {
        worktree.is_linked_worktree
            && worktree.branch.as_ref() == Some(&branch)
            && Path::new(&worktree.path).is_dir()
    })
}

pub(super) fn own_workspace(
    store: &Store,
    herdr: &Herdr,
    listed: &WorktreeList,
    worktree: &WorktreeEntry,
) -> anyhow::Result<OwnWorkspace> {
    let id = worktree.open_workspace_id.as_ref();
    let Some(id) = id.filter(|id| !id.is_empty()) else {
        return Ok(OwnWorkspace::Closed);
    };
    // The first tab of the repository's workspace may have been closed, and what is left is in
    // the worktree.
    if first_workspace(listed) == Some(id) {
        return Ok(OwnWorkspace::Occupied);
    }
    let open = herdr.workspaces().context("list herdr workspaces")?;
    let workspace = open.workspaces.iter().find(|it| it.workspace_id == *id);
    Ok(match workspace {
        Some(workspace) if is_shared(store, workspace)? => OwnWorkspace::Occupied,
        _ => OwnWorkspace::Open(id.clone()),
    })
}

/// The one that Herdr groups the worktrees of a repository with, if it is not told otherwise.
fn first_workspace(listed: &WorktreeList) -> Option<&String> {
    let first = listed.source.as_ref()?.source_workspace_id.as_ref();
    first.filter(|id| !id.is_empty())
}

/// Whether this is the shared workspace of a board, also one that the board does not use any more.
pub(super) fn is_shared(store: &Store, workspace: &Workspace) -> Result<bool, StoreError> {
    let boards = store.list_boards()?;
    Ok(boards.iter().any(|board| {
        board.workspace_id.as_ref() == Some(&workspace.workspace_id)
            || workspace.label.as_ref() == Some(&shared_workspace_label(board))
    }))
}

/// Whether this can be closed when `item` is Done, with everything in it: it was opened for that
/// item and is still called like it.
pub(super) fn is_opened_for(item: &Item, workspace: &Workspace) -> bool {
    let label = workspace.label.as_deref().unwrap_or_default();
    label.starts_with(&format!("[{}] ", item.key))
}

/// Whether a workspace is called like an item, whichever that is.
fn is_named_after_an_item(workspace: &Workspace) -> bool {
    let label = workspace.label.as_deref().unwrap_or_default();
    let key = label
        .strip_prefix('[')
        .and_then(|rest| rest.split_once("] "));
    key.is_some_and(|(key, _)| {
        let number = key.rsplit_once('-').map(|(_, number)| number);
        number.is_some_and(|number| number.parse::<u32>().is_ok())
    })
}

/// The workspace of the repository. The caller holds the lock of [`hold_workspaces`].
///
/// If there are several, it is the one that the human runs this in, or has the board open in, and
/// otherwise the oldest. If there is none, the board opens one, called like its shared workspace.
/// That stays the one for everybody until [`close_unused`] closes it.
pub(super) fn repository_workspace(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    repo: &Path,
    listed: &WorktreeList,
) -> anyhow::Result<Place> {
    let Some(first) = first_workspace(listed) else {
        // Whatever the board has used so far is not in the repository any more.
        store.set_board_workspace(board.id, None)?;
        return Ok(Place {
            is_first: true,
            ..open_shared_workspace(store, herdr, board, repo)?
        });
    };
    let open = herdr.workspaces().context("list herdr workspaces")?;
    let open = open.workspaces;
    // In `per-item` mode, those of the items are in the repository as well.
    let is_an_items = |id: &str| {
        let workspace = open.iter().find(|it| it.workspace_id == id);
        workspace.is_some_and(is_named_after_an_item)
    };
    let repository = listed.source.as_ref().and_then(|it| it.repo_key.as_ref());
    let is_in_repository = |id: &str| {
        let source = herdr.worktree_list_of(id).ok().and_then(|it| it.source);
        source.is_some_and(|it| {
            it.repo_key.as_ref() == repository && it.source_workspace_id.as_deref() == Some(id)
        })
    };
    // Herdr would not group worktrees with one whose own directory is gone, but open another.
    let is_first = !is_an_items(first) && !has_lost_its_directory(herdr, repo, first);
    if let Some(callers) = callers_workspace(herdr)
        && callers != *first
        && !is_an_items(&callers)
        && is_in_repository(&callers)
    {
        return Ok(Place::open(callers));
    }
    if is_first {
        return Ok(Place {
            is_first,
            ..Place::open(first.clone())
        });
    }
    let mut others = open.iter().filter(|it| {
        let is_linked = it.worktree.as_ref().is_some_and(|it| it.is_linked_worktree);
        !is_linked && !is_named_after_an_item(it)
    });
    if let Some(other) = others.find(|it| is_in_repository(&it.workspace_id)) {
        return Ok(Place::open(other.workspace_id.clone()));
    }
    store.set_board_workspace(board.id, None)?;
    open_shared_workspace(store, herdr, board, repo)
}

/// The workspace of the pane that this process runs in.
fn callers_workspace(herdr: &Herdr) -> Option<String> {
    own_pane(herdr)?.workspace_id
}

/// The pane that this process runs in, where it is now.
fn own_pane(herdr: &Herdr) -> Option<Pane> {
    herdr.pane(&own_pane_id()?).ok()
}

/// Bind the board to a single workspace, creating it on first use. The caller holds the lock of
/// [`hold_workspaces`].
///
/// `claim_board_workspace` makes the slot atomic across CLI processes and TUI
/// workers: when two starts race, the loser closes its duplicate workspace and
/// reuses the winner's.
pub(super) fn ensure_shared_workspace(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    repo: &Path,
) -> anyhow::Result<Place> {
    let label = shared_workspace_label(board);
    let workspaces = herdr.workspaces().context("list herdr workspaces")?;

    // Re-read the board: another start may have claimed the slot already.
    let current = store
        .board_by_id(board.id)?
        .ok_or_else(|| anyhow!("board {} disappeared", board.slug))?;
    if let Some(workspace_id) = current.workspace_id.as_deref() {
        if let Some(workspace) = workspaces
            .workspaces
            .iter()
            .find(|workspace| workspace.workspace_id == workspace_id)
            && !is_in_a_worktree(herdr, repo, workspace)
        {
            // An older version did not record which session it is in.
            store.claim_board_workspace(board.id, workspace_id)?;
            // Keep the label in sync if the board was renamed.
            if workspace.label.as_deref() != Some(label.as_str()) {
                let _ = herdr.workspace_rename(workspace_id, &label);
            }
            return Ok(Place::open(workspace_id.to_string()));
        }
        // The user closed the shared workspace, or an older version has opened it in the
        // worktree of an item; start a fresh one. The old one stays, others may be in there.
        store.set_board_workspace(board.id, None)?;
    }

    // Reuse a workspace left by an earlier start whose DB write was lost. The one of
    // another board with the same name has the same label.
    let boards = store.list_boards()?;
    let is_free = |id: &str| {
        let mut bound = boards.iter().filter_map(|it| it.workspace_id.as_deref());
        bound.all(|other| other != id)
    };
    if let Some(workspace_id) = workspaces
        .workspaces
        .iter()
        .find(|workspace| {
            workspace.label.as_deref() == Some(label.as_str())
                && is_free(&workspace.workspace_id)
                && !is_in_a_worktree(herdr, repo, workspace)
        })
        .map(|workspace| workspace.workspace_id.clone())
    {
        if store.claim_board_workspace(board.id, &workspace_id)? {
            return Ok(Place::open(workspace_id));
        }
        return Ok(Place::open(claimed_workspace(store, board.id)?));
    }
    open_shared_workspace(store, herdr, board, repo)
}

/// Whether this workspace was opened in the worktree of an item, be that still there or not, and
/// not in the repository `repo` of the board. When in doubt, it was not.
fn is_in_a_worktree(herdr: &Herdr, repo: &Path, workspace: &Workspace) -> bool {
    // The board may be that of a worktree.
    let is_an_items = |path: &str| !is_inside(repo, Path::new(path));
    if let Some(checkout) = &workspace.worktree
        && checkout.is_linked_worktree
    {
        // Herdr does not forget that, even if Git does.
        return checkout.checkout_path.as_deref().is_some_and(is_an_items);
    }
    let id = &workspace.workspace_id;
    match herdr.worktree_list_of(id) {
        Ok(listed) if first_workspace(&listed) == Some(id) => false,
        Ok(listed) => {
            let place = first_directory(herdr, id);
            let is_in = |worktree: &WorktreeEntry| {
                // Herdr names only the first workspace of each.
                worktree.open_workspace_id.as_ref() == Some(id)
                    || place
                        .as_deref()
                        .is_some_and(|place| is_inside(place, Path::new(&worktree.path)))
            };
            let mut worktrees = listed.worktrees.iter();
            worktrees.any(|it| it.is_linked_worktree && is_an_items(&it.path) && is_in(it))
        }
        // After a restart, Herdr does not know any more what the directory was.
        Err(error) if error.is_not_git() => {
            let is_gone = first_directory(herdr, id).is_some_and(|place| !place.exists());
            // A plain directory has no worktrees.
            is_gone && herdr.worktree_list(repo).is_ok()
        }
        Err(_) => has_lost_its_directory(herdr, repo, id),
    }
}

/// Whether the directory that a workspace was opened in is gone, like that of a worktree that was
/// removed. For Herdr it belongs there until a restart, whatever its tabs are in by now.
fn has_lost_its_directory(herdr: &Herdr, repo: &Path, id: &str) -> bool {
    let fails = || {
        let listed = herdr.worktree_list_of(id);
        listed.is_err_and(|error| error.is_worktree_list_failure())
    };
    // Somebody may just be creating a worktree, which Git does not get along with either.
    fails() && herdr.worktree_list(repo).is_ok() && fails()
}

/// Where the first tab of a workspace is, which is what Herdr goes by.
fn first_directory(herdr: &Herdr, id: &str) -> Option<PathBuf> {
    let tabs = herdr.tabs(id).ok()?.tabs;
    let first = &tabs.first()?.tab_id;
    let panes = herdr.panes().ok()?.panes;
    let pane = panes
        .into_iter()
        .find(|it| it.tab_id.as_ref() == Some(first));
    pane?.cwd.map(PathBuf::from)
}

fn is_inside(path: &Path, directory: &Path) -> bool {
    let real = |path: &Path| path.canonicalize().unwrap_or(path.to_path_buf());
    real(path).starts_with(real(directory))
}

fn is_same_directory(one: &Path, other: &Path) -> bool {
    one == other
        || matches!((one.canonicalize(), other.canonicalize()), (Ok(one), Ok(other)) if one == other)
}

/// Open the shared workspace of the board in its repository, and bind the board to it.
fn open_shared_workspace(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    repo: &Path,
) -> anyhow::Result<Place> {
    let created = herdr
        .workspace_create(repo, &shared_workspace_label(board))
        .with_context(|| format!("create shared workspace for {}", board.slug))?;
    let workspace_id = created.workspace.workspace_id;
    if workspace_id.is_empty() {
        return Err(anyhow!("herdr returned an empty workspace id"));
    }
    if store.claim_board_workspace(board.id, &workspace_id)? {
        let tab_id = created
            .tab
            .map(|tab| tab.tab_id)
            .filter(|tab_id| !tab_id.is_empty())
            .or_else(|| created.root_pane.tab_id.clone())
            .filter(|tab_id| !tab_id.is_empty());
        let pane_id = created.root_pane.pane_id;
        let root_tab = match (tab_id, pane_id.is_empty()) {
            (Some(tab_id), false) => Some(RootTab { tab_id, pane_id }),
            _ => None,
        };
        return Ok(Place {
            root_tab,
            ..Place::open(workspace_id)
        });
    }

    // Lost the race: keep the winner's workspace and drop ours.
    let _ = herdr.workspace_close(&workspace_id);
    Ok(Place::open(claimed_workspace(store, board.id)?))
}

fn claimed_workspace(store: &Store, board_id: i64) -> anyhow::Result<String> {
    store
        .board_by_id(board_id)?
        .and_then(|board| board.workspace_id)
        .ok_or_else(|| anyhow!("could not claim a shared workspace for board {board_id}"))
}

pub(super) fn shared_workspace_label(board: &Board) -> String {
    shared_label(&board.name)
}

/// The same for the board called `name`.
pub(super) fn shared_label(name: &str) -> String {
    format!("{name} · scrum")
}

/// What is open in Herdr while the tabs of finished rounds are closed.
pub(super) struct OpenWorkspaces<'a> {
    herdr: &'a Herdr,
    /// `None` if something was opened or closed since.
    listed: Option<Vec<Workspace>>,
}

impl<'a> OpenWorkspaces<'a> {
    pub fn new(herdr: &'a Herdr) -> Self {
        Self {
            herdr,
            listed: None,
        }
    }

    /// `None` if Herdr does not say.
    pub fn list(&mut self) -> Option<&[Workspace]> {
        if self.listed.is_none() {
            self.listed = Some(self.herdr.workspaces().ok()?.workspaces);
        }
        self.listed.as_deref()
    }

    /// Close a tab that nobody uses any more. Returns whether it is gone, be it because it was
    /// gone already, so that the caller can forget it. Otherwise it is worth another try later.
    ///
    /// Herdr closes a workspace with its last tab. That of the worktree of an item stays open
    /// for as long as `goes_on` says that there is more to come, with a plain shell in it. So
    /// does one that worktrees are grouped with, whose last tab Herdr would refuse to close.
    pub fn close_tab(
        &mut self,
        store: &Store,
        workspace: Option<&str>,
        tab: Option<&str>,
        goes_on: impl FnOnce() -> bool,
    ) -> bool {
        let Some(tab) = tab else {
            return false;
        };
        let herdr = self.herdr;
        let open = self.list().unwrap_or_default();
        let last = open.iter().find(|it| {
            Some(it.workspace_id.as_str()) == workspace
                && it.tab_count == Some(1)
                && it.active_tab_id.as_deref() == Some(tab)
        });
        let stays_open_in = last.and_then(|last| {
            if has_group(last, open) {
                return checkout_of(last);
            }
            worktree_to_keep_open(store, last).filter(|_| goes_on())
        });
        if let Some(checkout) = stays_open_in
            && let Some(last) = last
            && herdr
                .tab_create(&last.workspace_id, &checkout, SHELL_TAB)
                .is_err()
        {
            return false;
        }
        let is_gone = match close_tab(herdr, tab) {
            Ok(()) => true,
            Err(error) => error.to_string().to_ascii_lowercase().contains("not found"),
        };
        self.listed = None;
        is_gone
    }
}

/// Whether worktrees are open that are grouped with this workspace.
fn has_group(workspace: &Workspace, open: &[Workspace]) -> bool {
    let Some(checkout) = &workspace.worktree else {
        return false;
    };
    let mut others = open.iter().filter_map(|it| it.worktree.as_ref());
    !checkout.is_linked_worktree
        && others.any(|it| it.is_linked_worktree && it.repo_key == checkout.repo_key)
}

/// The directory of the repository or worktree that a workspace belongs to for good.
fn checkout_of(workspace: &Workspace) -> Option<PathBuf> {
    let checkout = workspace.worktree.as_ref()?.checkout_path.as_ref()?;
    Some(PathBuf::from(checkout)).filter(|checkout| checkout.is_dir())
}

/// The same for the workspace of a worktree that is not used for anything else.
fn worktree_to_keep_open(store: &Store, workspace: &Workspace) -> Option<PathBuf> {
    let is_wanted = workspace.worktree.as_ref()?.is_linked_worktree
        && !is_shared(store, workspace).unwrap_or(true);
    checkout_of(workspace).filter(|_| is_wanted)
}

/// Close the workspace that the board has opened for the repository if nobody needs it: no
/// worktree is open, and nobody has done anything in it. Returns whether it is closed.
///
/// When in doubt, it stays. What the human has in there is worth more than a tidy list.
pub(super) fn close_unused(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    open: &[Workspace],
) -> anyhow::Result<bool> {
    let (Some(id), Some(repo)) = (&board.workspace_id, &board.repo_root) else {
        return Ok(false);
    };
    let repo = Path::new(repo);
    let label = shared_workspace_label(board);
    let seems_unused = |open: &[Workspace]| {
        let workspace = open.iter().find(|it| it.workspace_id == *id);
        workspace.is_some_and(|it| {
            it.label.as_ref() == Some(&label)
                && it.tab_count == Some(1)
                && it.pane_count == Some(1)
                && !has_group(it, open)
                // Nobody looks at it. On a computer that nobody sits at, Herdr has the focus on
                // the only one there is.
                && (!it.focused || open.len() == 1)
        })
    };
    if !seems_unused(open) {
        return Ok(false);
    }
    // Somebody may be about to open something in it, or to group a worktree with it.
    let locks = (
        hold_worktrees(repo, Duration::ZERO),
        hold_workspaces(store, Duration::ZERO),
    );
    let (Ok(_worktrees), Ok(_workspaces)) = locks else {
        return Ok(false);
    };
    if !seems_unused(&herdr.workspaces()?.workspaces) {
        return Ok(false);
    }
    let tabs = herdr.tabs(id)?.tabs;
    let panes = herdr.panes()?.panes;
    let mut panes = panes
        .iter()
        .filter(|it| it.workspace_id.as_ref() == Some(id));
    let (Some(pane), None, [tab]) = (panes.next(), panes.next(), &tabs[..]) else {
        return Ok(false);
    };
    let is_where_it_was = pane
        .cwd
        .as_deref()
        .is_some_and(|cwd| is_same_directory(Path::new(cwd), repo));
    if !is_plain(tab)
        || !is_where_it_was
        || !herdr.pane_process(&pane.pane_id)?.is_idle()
        || has_run_a_command(&herdr.pane_read(&pane.pane_id, LINES)?)
    {
        return Ok(false);
    }
    herdr.workspace_close(id)?;
    store.set_board_workspace(board.id, None)?;
    Ok(true)
}

/// Whether this is the tab that its workspace came with, before anybody has used it for anything,
/// which would have given it a name, or the one that has taken its place.
fn is_plain(tab: &TabInfo) -> bool {
    let label = tab.label.as_deref();
    (is_root(tab) && label == Some("1")) || label == Some(SHELL_TAB)
}

/// Herdr numbers the tabs of a workspace in the order in which they are opened.
fn is_root(tab: &TabInfo) -> bool {
    tab.tab_id.ends_with(":t1")
}

/// Whether a shell shows its prompt more than once, as it does after each command.
fn has_run_a_command(text: &str) -> bool {
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let prompt = lines.next_back().unwrap_or_default();
    // The rest of it may tell the time.
    let start = prompt.split_whitespace().next().unwrap_or_default();
    lines.any(|line| line.starts_with(start))
}

/// Close what a cancelled item has open in the workspace of its worktree, and have the programs
/// ended that its agents have left running. The worktree stays.
///
/// The workspace closes too, unless the human has opened a tab in it, or runs this in there.
/// Best effort: what caused it must succeed even when Herdr is down.
pub(super) fn close_cancelled(herdr: &Herdr, store: &Store, board: &Board, item: &Item) {
    let Some(repo) = board.repo_root.as_deref().map(Path::new) else {
        return;
    };
    let Ok(listed) = herdr.worktree_list(repo) else {
        return;
    };
    let Some(worktree) = worktree_of(&listed, board, item) else {
        return;
    };
    // They may be all that is left. If the workspace stays open, so do they.
    let checkout = Some(Path::new(&worktree.path));
    Leftovers::of_item(store, herdr, board, item, &[], checkout).end();
    let Ok(OwnWorkspace::Open(id)) = own_workspace(store, herdr, &listed, worktree) else {
        return;
    };
    // A board gets out of there before anything closes.
    let is_in_there = own_pane(herdr).is_some_and(|pane| {
        pane.workspace_id.as_ref() == Some(&id) && !board_pane::shows_a_board(&pane)
    });
    let Ok(tabs) = herdr.tabs(&id) else {
        return;
    };
    let of_item = format!("[{}] ", item.key);
    let is_ours = |tab: &TabInfo| {
        let label = tab.label.as_deref().unwrap_or_default();
        is_root(tab) || label == SHELL_TAB || label.starts_with(&of_item)
    };
    if is_in_there {
        return;
    }
    if tabs.tabs.iter().all(is_ours) {
        let _ = close_workspace(herdr, &id, Some(repo));
        return;
    }
    for tab in tabs.tabs.iter().filter(|tab| is_ours(tab)) {
        let _ = close_tab(herdr, &tab.tab_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shell_that_nobody_has_used_shows_one_prompt() {
        for unused in [
            "",
            "\n\n",
            "Mac:repo me$ ",
            "Welcome back!\n\n➜  repo git:(main) ",
            "repo on main via 🦀 v1.99\n❯\n",
            "╭─ ~/repo  main                      10:12:44\n╰─ \n",
        ] {
            assert!(!has_run_a_command(unused), "{unused:?}");
        }
        for used in [
            "Mac:repo me$ ls\nsrc\nMac:repo me$ ",
            "➜  repo git:(main) git switch x\n➜  repo git:(x) ",
            "repo on main\n❯ true\n\nrepo on main\n❯",
        ] {
            assert!(has_run_a_command(used), "{used:?}");
        }
    }

    #[test]
    fn only_the_workspace_of_an_item_is_called_like_one() {
        let named = |label: &str| Workspace {
            label: Some(label.to_string()),
            ..Workspace::default()
        };
        assert!(is_named_after_an_item(&named("[S-12] Fix login")));
        for other in ["demo · scrum", "[draft] notes", "S-12", "[S-12]", ""] {
            assert!(!is_named_after_an_item(&named(other)), "{other}");
        }
    }
}
