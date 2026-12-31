//! Leftover Programs: what an agent has started and what still runs when the board ends it.
//!
//! Herdr ends what belongs to the terminal of a pane when it closes that. Agents run their
//! commands without it, so whatever they leave in the background goes on for hours, and nobody
//! sees it. All that closes the pane of an agent therefore looks here first, [`Leftovers`].
//! `rules` says which programs are the agent's, once for all of them.
//!
//! An agent that has only reported keeps all it has: the human may want to try it.
//!
//! Ending them takes seconds, for which neither the board on the screen nor a command waits. A
//! process of its own does it, [`end`], once the pane is closed. If that does not close, its
//! programs are left alone. Whatever goes wrong here never keeps anybody from their work.

mod ending;
mod rules;

pub use ending::end;

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use self::rules::{Case, Pane, Seen, judge};
use super::worktree::item_worktree_path;
use crate::config;
use crate::domain::{Board, Item, MergeAhead};
use crate::herdr::Herdr;
use crate::process;
use crate::process_list::{self, Process, ProcessId, is_orphan};
use crate::store::{AgentPane, Store};

/// One program that an agent may have left.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Program {
    #[serde(flatten)]
    id: ProcessId,
    name: String,
}

/// Programs to end once the pane that they come from is closed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Group {
    /// What runs in the pane until then. `None` if it is closed already.
    shell: Option<ProcessId>,
    programs: Vec<Program>,
}

/// What is left to do for an item, for the process that does it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Order {
    groups: Vec<Group>,
    /// To tell the human about, and nothing else.
    unsure: Vec<Program>,
}

/// The programs that the agents of an item leave. Look for them before anything closes or is
/// removed: later on, nothing tells any more whose they are.
#[derive(Debug, Clone, Default)]
#[must_use = "nothing happens until `end` is called"]
pub struct Leftovers(Option<Found>);

#[derive(Debug, Clone)]
struct Found {
    board: String,
    key: String,
    order: Order,
}

impl Leftovers {
    /// Of all agents of `item`, which is over, or whose agent is taken from it. `item` still has
    /// its link. `also` are further panes with an agent of it.
    ///
    /// `worktree` is the one that was made for the item. In any other mode there is none: the
    /// agent works where the human does.
    pub(super) fn of_item(
        store: &Store,
        herdr: &Herdr,
        board: &Board,
        item: &Item,
        also: &[&str],
        worktree: Option<&Path>,
    ) -> Self {
        let look = || {
            let socket = herdr.socket().to_string_lossy().into_owned();
            // The ids are those of somebody else in any other session.
            if store.session_of_item(item.id).ok()? != socket {
                return None;
            }
            let since = store.first_agent_at(item.id).ok()??;
            let mut panes = Vec::from_iter(store.agent_pane(item).ok()?);
            panes.extend(store.round_panes(item.id, &socket).ok()?);
            for id in also {
                if panes.iter().all(|pane| pane.id != *id) {
                    panes.push(AgentPane::of_round(id.to_string(), None));
                }
            }
            find(herdr, repo_of(board), &panes, worktree, true, since)
        };
        Self::found(store, item.id, look)
    }

    /// Of a Reviewer or a Finalizer whose tab is closed, and that was in its `pane` at `seen_at`.
    /// The item can go on, with the programs that its other agents have left.
    pub(super) fn of_round(
        store: &Store,
        herdr: &Herdr,
        board: &Board,
        item_id: i64,
        pane: Option<&str>,
        seen_at: Option<&str>,
    ) -> Self {
        let Ok(Some(item)) = store.get_item_by_id(board.id, item_id) else {
            return Self::default();
        };
        let look = || {
            let since = store.first_agent_at(item.id).ok()??;
            let pane = AgentPane::of_round(pane?.to_string(), seen_at);
            let worktree = item_worktree_path(board, &item);
            find(
                herdr,
                repo_of(board),
                &[pane],
                worktree.as_deref(),
                false,
                since,
            )
        };
        Self::found(store, item.id, look)
    }

    /// Of a Finalizer that has prepared an item ahead, in a checkout of its own.
    pub(super) fn of_ahead(store: &Store, herdr: &Herdr, repo: &Path, ahead: &MergeAhead) -> Self {
        let look = || {
            // Without its brief, it has not begun with anything.
            let briefed_at = ahead.briefed_at.as_deref()?;
            let pane = AgentPane::of_round(ahead.pane_id.clone()?, Some(briefed_at));
            let checkout = Path::new(&ahead.checkout);
            let since = ahead.started_at.parse().ok()?;
            find(herdr, Some(repo), &[pane], Some(checkout), true, since)
        };
        Self::found(store, ahead.item_id, look)
    }

    fn found(store: &Store, item_id: i64, look: impl FnOnce() -> Option<Order>) -> Self {
        // In a unit test, this is not the program, and a fake Herdr answers.
        let found = (!cfg!(test)).then(|| {
            let order = look().filter(|order| !order.is_empty())?;
            let (board, key) = store.address_of(item_id).ok()??;
            Some(Found { board, key, order })
        });
        Self(found.flatten())
    }

    /// Have them ended, without waiting for that. If the panes close in this process, or end it,
    /// this has to come first.
    pub fn end(self) {
        let Some(Found { board, key, order }) = self.0 else {
            return;
        };
        if let Ok(order) = serde_json::to_string(&order) {
            let args = ["--board", &board, "item", "end-leftovers", &key, &order];
            let _ = process::begin_beyond_the_pane(&args);
        }
    }
}

impl Order {
    fn is_empty(&self) -> bool {
        self.unsure.is_empty() && self.groups.iter().all(|group| group.programs.is_empty())
    }
}

/// Look for what the agents in these `panes` leave. `None` if that must not or cannot be known.
fn find(
    herdr: &Herdr,
    repo: Option<&Path>,
    panes: &[AgentPane],
    worktree: Option<&Path>,
    is_over: bool,
    since: Timestamp,
) -> Option<Order> {
    let socket = herdr.socket();
    if !may_end_programs_of(&socket) {
        return None;
    }
    let repo = repo.map(real);
    // Somebody may use the worktree of an item as the repository of a board.
    let place = worktree
        .map(real)
        .filter(|place| repo.as_ref().is_none_or(|repo| !repo.starts_with(place)));
    let panes = panes.iter().filter_map(|pane| pane_of(herdr, pane));
    let case = Case {
        panes: panes.collect(),
        sockets: [socket.clone(), real(&socket)]
            .map(|path| path.to_string_lossy().into_owned())
            .into(),
        checkouts: place.iter().chain(&repo).cloned().collect(),
        place,
        is_over,
        since,
        own_pid: process_list::own_pid(),
        own_program: std::env::current_exe().ok(),
    };
    let all = look_around();
    let judged = judge(&all, &case);

    let programs = |pids: &HashSet<u32>| {
        let theirs = all.iter().filter(|seen| pids.contains(&seen.process.pid()));
        let programs = theirs.map(|seen| Program {
            id: seen.process.id,
            name: seen.name(),
        });
        let mut programs: Vec<Program> = programs.collect();
        // What starts others hears first that it is over.
        programs.sort_by_key(|program| (program.id.began, program.id.pid));
        programs
    };
    let groups = case.panes.iter().zip(&judged.certain);
    let groups = groups.map(|(pane, pids)| Group {
        shell: pane.shell.as_ref().map(|shell| shell.id),
        programs: programs(pids),
    });
    Some(Order {
        groups: groups.collect(),
        unsure: programs(&judged.unsure),
    })
}

/// The pane of an agent as it is now. `None` if Herdr does not say, or if what it says cannot be.
fn pane_of(herdr: &Herdr, recorded: &AgentPane) -> Option<Pane> {
    let closed = |closed_by| Pane {
        ids: vec![recorded.id.clone()],
        shell: None,
        closed_by,
        since: recorded.since,
    };
    let current = match herdr.pane(&recorded.id) {
        Ok(pane) => pane.pane_id,
        Err(error) if error.is_not_found() || error.is_not_running() => return Some(closed(None)),
        Err(_) => return None,
    };
    let shell = herdr.pane_process(&current).ok()?.shell_pid?;
    let shell = process_list::read(shell)?;
    if !shell.leads_its_session() || !shell.has_terminal {
        return None;
    }
    if !recorded.is_seen_after(shell.began_at) {
        // It is somebody else's by now, or a new one in its place.
        return Some(closed(Some(shell.began_at)));
    }
    let mut ids = vec![recorded.id.clone()];
    if current != recorded.id {
        ids.push(current);
    }
    Some(Pane {
        ids,
        shell: Some(shell),
        closed_by: None,
        since: recorded.since,
    })
}

fn look_around() -> Vec<Seen> {
    let processes = process_list::list();
    let seen = processes.iter().filter_map(|process: &Process| {
        let mut seen = Seen {
            process: process.clone(),
            launch: process_list::launch(process.pid()).unwrap_or_default(),
            directory: None,
        };
        if is_orphan(process, &processes) {
            seen.directory = process_list::directory(process.pid());
        }
        // Until here, another one may have got its number.
        process_list::is_running(process.id).then_some(seen)
    });
    seen.collect()
}

/// Whether this program may end anything that belongs to the Herdr session of `socket`.
///
/// Whoever tries a development build does that with a board of its own, but often inside the
/// session that they work in. Its panes have the same ids as those of a fake Herdr. So such a
/// build only ends what belongs to a session that was set up next to that board.
fn may_end_programs_of(socket: &Path) -> bool {
    let state = config::plugin_state_dir();
    !cfg!(debug_assertions) || socket.parent().is_some_and(|dir| state.starts_with(dir))
}

fn repo_of(board: &Board) -> Option<&Path> {
    board.repo_root.as_deref().map(Path::new)
}

fn real(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}
