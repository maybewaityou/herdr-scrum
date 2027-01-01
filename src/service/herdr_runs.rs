//! Herdr has started again: which of the ids on record are still those of our items.
//!
//! A server of Herdr gives every workspace another id. One that starts again restores those of
//! before with their ids, but the ids of closed ones go to new ones from then on. What is on record
//! about an item can then lead to somebody else's workspace, or to an agent that would get a
//! message that is not for it. So the board looks once for each run of a server, before it uses
//! any id ([`recognize`]). What it does not know for certain to be the same counts as closed, and
//! everything goes on as if it were.
//!
//! The same happens when an update of Herdr hands all panes over to a new server, but there the
//! shells in them go on, which shows that the workspace is the one of before.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use anyhow::Context;
use jiff::Timestamp;

use super::start::label_of;
use super::workspaces::shared_label;
use crate::domain::Item;
use crate::herdr::{Agent, Herdr, Pane, Workspace};
use crate::process_list;
use crate::store::{
    HerdrRun, IdOf, RecordedId, SeenAgent, SeenWorkspace, SeenWorkspaces, Store, StoreError,
    workspace_of,
};

/// Find out whether Herdr has started again since somebody looked, and if so, have the ids that
/// may be somebody else's by now count as closed. Returns the run that all others are of, unless
/// that cannot be seen from here.
///
/// Whoever uses ids that are on record calls this before reading them. It costs next to nothing
/// if Herdr has not started again. An error means that Herdr does not answer, and then no id may
/// be used.
pub fn recognize(store: &mut Store, herdr: &Herdr) -> anyhow::Result<Option<String>> {
    // What a copy says is about the Herdr of another Machine.
    if store.is_copy() {
        return Ok(None);
    }
    let Some(run) = herdr.run() else {
        return Ok(None);
    };
    let socket = herdr.socket().to_string_lossy().into_owned();
    let known = store.herdr_run(&socket)?;
    if known.as_ref().is_some_and(|known| known.id == run) {
        return Ok(Some(run));
    }
    let recorded = store.recorded_ids(&socket)?;
    let (mut gone, mut workspaces) = (Vec::new(), SeenWorkspaces::new());
    if !recorded.is_empty() {
        let now = Now::look(herdr)?;
        let same: Vec<&RecordedId>;
        (same, gone) = recorded.iter().partition(|id| now.has(id, known.as_ref()));
        workspaces = now.seen(&same);
    }
    let known = known.map(|known| known.id);
    store.follow_herdr_run(&socket, known.as_deref(), &run, &gone, &workspaces)?;
    Ok(Some(run))
}

/// [`recognize`] for something that is done with the link of `item`, which was read before.
/// Returns the item with the link that it has after that.
pub(super) fn recognize_link(
    store: &mut Store,
    herdr: &Herdr,
    item: &Item,
) -> anyhow::Result<Item> {
    recognize(store, herdr)?;
    let mut item = item.clone();
    if let Some(now) = store.get_item_by_id(item.board_id, item.id)? {
        item.workspace_id = now.workspace_id;
        item.tab_id = now.tab_id;
        item.pane_id = now.pane_id;
        item.agent_name = now.agent_name;
    }
    Ok(item)
}

/// Take down how the workspaces with something on record look in `run`, for the time when Herdr
/// has started again: the human can have given them or the `agents` in them other names.
pub(super) fn remember(
    store: &mut Store,
    herdr: &Herdr,
    run: &str,
    agents: &[Agent],
) -> Result<(), StoreError> {
    let socket = herdr.socket().to_string_lossy().into_owned();
    let recorded = store.recorded_ids(&socket)?;
    let seen = if recorded.is_empty() {
        SeenWorkspaces::new()
    } else {
        // What was known before still holds if Herdr does not answer.
        let Ok(open) = herdr.workspaces() else {
            return Ok(());
        };
        seen(
            &open.workspaces,
            agents,
            &recorded.iter().collect::<Vec<_>>(),
        )
    };
    let known = store.herdr_run(&socket)?;
    if known.is_some_and(|known| known.id == run && known.workspaces != seen) {
        store.record_seen_workspaces(&socket, run, &seen)?;
    }
    Ok(())
}

/// How those of the workspaces `open` look that have something of `recorded` in them.
fn seen(open: &[Workspace], agents: &[Agent], recorded: &[&RecordedId]) -> SeenWorkspaces {
    let wanted: BTreeSet<&str> = recorded.iter().map(|id| id.workspace()).collect();
    let open = open.iter().filter(|it| wanted.contains(&*it.workspace_id));
    let seen = open.map(|workspace| {
        let id = &workspace.workspace_id;
        let agents = agents.iter().filter_map(|agent| {
            let pane = agent.pane_id.as_ref()?;
            (workspace_of(pane) == id).then(|| (pane.clone(), identity(agent)))
        });
        let seen = SeenWorkspace {
            label: workspace
                .label
                .as_deref()
                .map(|it| own_label(it).to_string()),
            agents: agents.collect(),
        };
        (id.clone(), seen)
    });
    seen.collect()
}

fn identity(agent: &Agent) -> SeenAgent {
    let session = agent.agent_session.as_ref();
    SeenAgent {
        name: agent.name.clone().filter(|name| !name.is_empty()),
        session: session.and_then(|session| session.value.clone()),
    }
}

/// What Herdr has open now.
struct Now<'a> {
    herdr: &'a Herdr,
    workspaces: Vec<Workspace>,
    agents: Vec<Agent>,
    panes: Vec<Pane>,
    /// When the shells have begun, by the ids of their panes, as far as somebody had to know.
    shells: RefCell<HashMap<String, Option<Timestamp>>>,
}

impl<'a> Now<'a> {
    fn look(herdr: &'a Herdr) -> anyhow::Result<Self> {
        Ok(Self {
            herdr,
            workspaces: herdr
                .workspaces()
                .context("list herdr workspaces")?
                .workspaces,
            agents: herdr.agents().context("read herdr agents")?.agents,
            panes: herdr.panes().context("list herdr panes")?.panes,
            shells: RefCell::default(),
        })
    }

    fn seen(&self, recorded: &[&RecordedId]) -> SeenWorkspaces {
        seen(&self.workspaces, &self.agents, recorded)
    }

    /// Whether an id still is the one that was recorded, or that of something that has closed in
    /// a workspace which is still the same: nothing new gets that either.
    fn has(&self, recorded: &RecordedId, known: Option<&HerdrRun>) -> bool {
        let open = self.workspaces.iter();
        let Some(workspace) = open
            .clone()
            .find(|it| it.workspace_id == recorded.workspace())
        else {
            // The next workspace may get the id.
            return false;
        };
        let seen = known.and_then(|known| known.workspaces.get(&workspace.workspace_id));
        seen.is_some_and(|seen| self.is_as_seen(workspace, seen))
            || self.is_told_by_its_name(workspace, recorded)
            || self.goes_on_since(workspace, recorded.at.max(known.map(|known| known.seen_at)))
    }

    fn is_as_seen(&self, workspace: &Workspace, seen: &SeenWorkspace) -> bool {
        let label = seen.label.as_deref();
        let is_called_the_same = label.is_some()
            && label == workspace.label.as_deref().map(own_label)
            && !self.is_named_by_herdr(workspace);
        is_called_the_same
            || self.agents.iter().any(|agent| {
                let pane = agent.pane_id.as_deref().unwrap_or_default();
                let now = identity(agent);
                let is_same = |then: &SeenAgent| {
                    (now.name.is_some() && now.name == then.name)
                        || (now.session.is_some() && now.session == then.session)
                };
                seen.agents.get(pane).is_some_and(is_same)
            })
    }

    /// Whether the agent of the item is in there, or the workspace is called as the board calls
    /// that of the item. The latter says nothing about a pane or a tab: the board may have opened
    /// the workspace again for others, before anybody looked at the runs of Herdr.
    fn is_told_by_its_name(&self, workspace: &Workspace, recorded: &RecordedId) -> bool {
        let is_its_agent = |agent: &Agent| {
            let pane = agent.pane_id.as_deref().unwrap_or_default();
            let is_there = match recorded.of {
                IdOf::Pane => pane == recorded.id,
                IdOf::Workspace | IdOf::Tab => workspace_of(pane) == workspace.workspace_id,
            };
            is_there && recorded.agent.is_some() && agent.name == recorded.agent
        };
        let label = own_label(workspace.label.as_deref().unwrap_or_default());
        let is_its_label = || {
            let of_item = recorded.item.as_ref();
            of_item.is_some_and(|(key, title)| label == label_of(key, title))
                || label == shared_label(&recorded.board_name)
        };
        let is_workspace = recorded.of == IdOf::Workspace;
        self.agents.iter().any(is_its_agent) || (is_workspace && is_its_label())
    }

    /// Whether Herdr calls a workspace like this if nobody gives it a name: like the repository or
    /// the directory that it was opened in. Another one that is opened there gets the same.
    fn is_named_by_herdr(&self, workspace: &Workspace) -> bool {
        let label = own_label(workspace.label.as_deref().unwrap_or_default());
        let panes = self.panes_in(workspace);
        let checkout = workspace.worktree.as_ref();
        let checkout = checkout.and_then(|it| it.checkout_path.as_deref());
        let mut places = panes.filter_map(|pane| pane.cwd.as_deref()).chain(checkout);
        matches!(label, "" | "~" | "/")
            || places.any(|place| {
                let mut names = Path::new(place).iter();
                names.any(|name| name == label)
            })
    }

    /// Whether something that ran in a pane of the workspace at the time `then` still does. The
    /// times on record are rounded down to seconds.
    fn goes_on_since(&self, workspace: &Workspace, then: Option<Timestamp>) -> bool {
        let Some(then) = then else {
            return false;
        };
        self.panes_in(workspace).any(|pane| {
            let mut shells = self.shells.borrow_mut();
            let began_at = shells.entry(pane.pane_id.clone()).or_insert_with(|| {
                let process = self.herdr.pane_process(&pane.pane_id).ok()?;
                Some(process_list::read(process.shell_pid?)?.began_at)
            });
            began_at.is_some_and(|began_at| began_at.as_second() <= then.as_second())
        })
    }

    fn panes_in(&self, workspace: &Workspace) -> impl Iterator<Item = &Pane> {
        let id = &workspace.workspace_id;
        let panes = self.panes.iter();
        panes.filter(move |pane| workspace_of(&pane.pane_id) == id)
    }
}

/// A label without the number that some plugins of Herdr put in front of each, such as `[3] `: it
/// says where in the list the workspace is at the moment.
fn own_label(label: &str) -> &str {
    let numbered = label
        .strip_prefix('[')
        .and_then(|rest| rest.split_once("] "));
    match numbered {
        Some((number, rest)) if number.parse::<u32>().is_ok() => rest,
        _ => label,
    }
}
