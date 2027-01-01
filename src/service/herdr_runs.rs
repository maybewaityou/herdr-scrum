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
use crate::herdr::{Agent, Herdr, HerdrError, Pane, Workspace};
use crate::process_list;
use crate::store::{
    HerdrRun, IdOf, RecordedId, SeenAgent, SeenWorkspace, SeenWorkspaces, Store, StoreError,
    original_id, workspace_of,
};

/// Find out whether Herdr has started again since somebody looked, and if so, have the ids that
/// may be somebody else's by now count as closed. Returns the run that all others are of, unless
/// that cannot be seen from here or Herdr is not running: then no id leads anywhere.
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
        let now = match Now::look(herdr) {
            // A server that was killed has left its socket behind.
            Err(error) if is_not_running(&error) => return Ok(None),
            now => now?,
        };
        let same: Vec<&RecordedId>;
        (same, gone) = recorded.iter().partition(|id| now.has(id, known.as_ref()));
        workspaces = now.seen(&same);
    }
    let known = known.map(|known| known.id);
    store.follow_herdr_run(&socket, known.as_deref(), &run, &gone, &workspaces)?;
    Ok(Some(run))
}

fn is_not_running(error: &anyhow::Error) -> bool {
    let error = error.downcast_ref::<HerdrError>();
    error.is_some_and(HerdrError::is_not_running)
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

/// The session of the agent that runs in `pane_id`, if Herdr lists it and says.
pub(super) fn session_in_pane(herdr: &Herdr, pane_id: &str) -> Option<String> {
    let agents = herdr.agents().ok()?;
    agents
        .agents
        .into_iter()
        .find(|agent| agent.pane_id.as_deref() == Some(pane_id))
        .and_then(|agent| agent_session(&agent))
}

/// What Herdr lists of the agent that is linked to an item.
pub(super) struct RunningAgent {
    /// The agent that is confirmed to be the one that the item is linked to.
    pub same: Option<Agent>,
    /// Another agent that has its name or pane, when it is not the same one.
    pub other: Option<Agent>,
    /// The session on record for the agent of the item, if there is one.
    pub session: Option<String>,
}

/// The session on record for the agent of `item`: from its link, or from what was seen of its
/// pane in the run of Herdr before it was recognized again.
pub(super) fn session_on_record(
    store: &Store,
    herdr: &Herdr,
    item: &Item,
) -> Result<Option<String>, StoreError> {
    let socket = herdr.socket().to_string_lossy().into_owned();
    let before = store.herdr_run(&socket)?;
    Ok(match store.linked_agent_session(item.id)? {
        Some(session) => Some(session),
        None => seen_session(before.as_ref(), item),
    })
}

/// Find the agent linked to `item` among those that Herdr lists now.
///
/// It is the same if its session is the one that was recorded with the link, or if it runs in the
/// pane of the item, which [`recognize_link`] keeps only while it is confirmed to be the item's.
/// A name alone does not count: people give names, and another agent can have the same later.
/// `other` is such an agent, when one runs and the agent of the item cannot be confirmed.
pub(super) fn running_agent(
    store: &mut Store,
    herdr: &Herdr,
    item: &Item,
) -> anyhow::Result<RunningAgent> {
    let session = session_on_record(store, herdr, item)?;
    let item = recognize_link(store, herdr, item)?;
    let agents = herdr.agents()?.agents;
    let pane = item
        .pane_id
        .as_deref()
        .filter(|pane| !pane.starts_with("gone:"));
    let same = match &session {
        Some(session) => agents
            .iter()
            .find(|agent| agent_session(agent).as_deref() == Some(session.as_str()))
            .cloned(),
        None => pane.and_then(|pane| {
            agents
                .iter()
                .find(|agent| agent.pane_id.as_deref() == Some(pane))
                .cloned()
        }),
    };
    let other = match &same {
        Some(_) => None,
        None => {
            let name = item.agent_name.as_deref();
            let linked_pane = item.pane_id.as_deref().map(original_id);
            agents
                .iter()
                .find(|agent| {
                    (name.is_some() && agent.name.as_deref() == name)
                        || (linked_pane.is_some() && agent.pane_id.as_deref() == linked_pane)
                })
                .cloned()
        }
    };
    Ok(RunningAgent {
        same,
        other,
        session,
    })
}

/// The session on record for the pane of `item`, before Herdr was recognized again.
fn seen_session(run: Option<&HerdrRun>, item: &Item) -> Option<String> {
    let run = run?;
    let pane = original_id(item.pane_id.as_deref()?);
    let workspace = item
        .workspace_id
        .as_deref()
        .map(original_id)
        .unwrap_or_else(|| workspace_of(pane));
    run.workspaces
        .get(workspace)?
        .agents
        .get(pane)?
        .session
        .clone()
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
    let sessions: Vec<(String, String)> = agents
        .iter()
        .filter_map(|agent| Some((agent.pane_id.clone()?, agent_session(agent)?)))
        .collect();
    if !store.is_copy() {
        store.record_linked_agent_sessions(&socket, &sessions)?;
    }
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
    SeenAgent {
        name: agent.name.clone().filter(|name| !name.is_empty()),
        session: agent_session(agent),
    }
}

/// What the agent calls its own session, as Herdr reports it.
pub(super) fn agent_session(agent: &Agent) -> Option<String> {
    let session = agent.agent_session.as_ref()?;
    session.value.clone().filter(|value| !value.is_empty())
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

#[cfg(test)]
mod tests {
    use super::*;

    use std::collections::BTreeMap;

    use serde_json::{Value, json};

    use crate::config::TEST_HERDR_BIN;
    use crate::domain::{Board, ItemKind, NewItem, Status};
    use crate::store::link_in_session;
    use crate::test_fake::write_fake;

    const AGENT: &str = "scrum-demo-s-1";

    fn linked_item() -> (Store, Board, Item) {
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", None);
        let board = board.expect("board");
        let item = NewItem {
            kind: ItemKind::Task,
            title: "first".to_string(),
            description: None,
            acceptance: None,
            priority: 3,
            points: None,
            difficulty: None,
            labels: vec![],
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
        };
        let key = store.create_item(board.id, &item, None).expect("item").key;
        let ready = store.move_item(board.id, &key, Status::Ready);
        ready.expect("ready");
        let item = store.start_item_link(board.id, &key, "w2", "w2:p1", Some("w2:t1"), AGENT);
        (store, board, item.expect("start"))
    }

    /// The workspace, the tab and the pane of S-1, which were recorded an hour ago.
    fn recorded() -> [RecordedId; 3] {
        let (store, ..) = linked_item();
        let socket = Herdr::new().socket();
        let ids = store.recorded_ids(&socket.to_string_lossy()).expect("ids");
        let mut ids: [RecordedId; 3] = ids.try_into().expect("three");
        for id in &mut ids {
            id.at = Some(minutes_ago(60));
        }
        ids
    }

    fn minutes_ago(minutes: i64) -> Timestamp {
        Timestamp::now() - jiff::SignedDuration::from_mins(minutes)
    }

    /// A Herdr with the workspace `w2`, in which `agents` are. Its shells began just now.
    fn now<'a>(herdr: &'a Herdr, label: &str, agents: Value) -> Now<'a> {
        let pane = |id: &str| Pane {
            pane_id: id.to_string(),
            cwd: Some("/home/user/demo/src".to_string()),
            ..Pane::default()
        };
        let began = ["w1:p1", "w2:p1", "w2:p2"].map(|id| (id.to_string(), Some(minutes_ago(0))));
        Now {
            herdr,
            workspaces: vec![Workspace {
                workspace_id: "w2".to_string(),
                label: Some(label.to_string()),
                ..Workspace::default()
            }],
            agents: serde_json::from_value(agents).expect("agents"),
            panes: vec![pane("w1:p1"), pane("w2:p1"), pane("w2:p2")],
            shells: RefCell::new(began.into()),
        }
    }

    /// What Herdr showed in `w2` half an hour ago.
    fn known(label: &str, name: Option<&str>, session: Option<&str>) -> HerdrRun {
        let agent = SeenAgent {
            name: name.map(String::from),
            session: session.map(String::from),
        };
        let seen = SeenWorkspace {
            label: Some(label.to_string()),
            agents: BTreeMap::from([("w2:p1".to_string(), agent)]),
        };
        HerdrRun {
            id: "before".to_string(),
            seen_at: minutes_ago(30),
            workspaces: SeenWorkspaces::from([("w2".to_string(), seen)]),
        }
    }

    /// Whether the workspace, the tab and the pane of S-1 are still the same.
    fn same(now: &Now<'_>, known: Option<&HerdrRun>) -> [bool; 3] {
        recorded().map(|id| now.has(&id, known))
    }

    const ALL: [bool; 3] = [true; 3];
    const NONE: [bool; 3] = [false; 3];

    #[test]
    fn nothing_shows_that_somebody_elses_workspace_is_that_of_the_item() {
        let herdr = Herdr::new();
        let other = json!([{ "name": "other", "pane_id": "w2:p1",
                             "agent_session": { "value": "b" } }]);
        let now = now(&herdr, "other", other);

        assert_eq!(same(&now, None), NONE);
        assert_eq!(
            same(&now, Some(&known("mine", Some(AGENT), Some("a")))),
            NONE
        );
        // Nor does what nobody has given a name to.
        let nameless = known("mine", None, None);
        assert_eq!(same(&now, Some(&nameless)), NONE);
    }

    #[test]
    fn a_closed_workspace_is_not_the_same_even_if_its_agent_goes_on_elsewhere() {
        let herdr = Herdr::new();
        let mut now = now(
            &herdr,
            "mine",
            json!([{ "name": AGENT, "pane_id": "w1:p1" }]),
        );
        now.workspaces[0].workspace_id = "w1".to_string();

        assert_eq!(same(&now, Some(&known("mine", Some(AGENT), None))), NONE);
    }

    #[test]
    fn the_agent_of_the_item_shows_where_it_is() {
        let herdr = Herdr::new();
        let at = |pane| now(&herdr, "other", json!([{ "name": AGENT, "pane_id": pane }]));

        assert_eq!(same(&at("w2:p1"), None), ALL);
        // Its workspace is the same, but its pane can be anybody's.
        assert_eq!(same(&at("w2:p2"), None), [true, true, false]);
        assert_eq!(same(&at("w1:p1"), None), NONE);
    }

    #[test]
    fn an_agent_is_the_one_that_was_seen_by_its_name_or_its_session() {
        let herdr = Herdr::new();
        let in_pane = |name: &str, session: &str| {
            let session = json!({ "value": session });
            let agent = json!([{ "name": name, "pane_id": "w2:p1", "agent_session": session }]);
            now(&herdr, "other", agent)
        };
        let known = known("mine", Some("helper"), Some("a"));

        assert_eq!(same(&in_pane("helper", "b"), Some(&known)), ALL);
        assert_eq!(same(&in_pane("renamed", "a"), Some(&known)), ALL);
        assert_eq!(same(&in_pane("renamed", "b"), Some(&known)), NONE);
    }

    #[test]
    fn a_label_shows_that_a_workspace_is_the_one_that_was_seen() {
        let herdr = Herdr::new();
        let now = |label| now(&herdr, label, json!([]));

        assert_eq!(same(&now("mine"), Some(&known("mine", None, None))), ALL);
        // The number is its place in the list.
        assert_eq!(
            same(&now("[4] mine"), Some(&known("mine", None, None))),
            ALL
        );
        assert_eq!(same(&now("yours"), Some(&known("mine", None, None))), NONE);
        // Herdr calls every workspace like this that is opened there.
        for label in ["demo", "[4] demo", "~", "/", ""] {
            let known = known(own_label(label), None, None);
            assert_eq!(same(&now(label), Some(&known)), NONE, "{label}");
        }
    }

    /// The board may have opened a workspace with this name again, for somebody else.
    #[test]
    fn what_the_board_calls_a_workspace_says_nothing_about_a_tab_or_a_pane() {
        let herdr = Herdr::new();
        for label in ["[S-1] first", "[4] [S-1] first", "Demo · scrum"] {
            let now = now(&herdr, label, json!([]));
            assert_eq!(same(&now, None), [true, false, false], "{label}");
        }
        for label in ["[S-1] of another board", "[S-11] first", "Other · scrum"] {
            assert_eq!(same(&now(&herdr, label, json!([])), None), NONE, "{label}");
        }
    }

    #[test]
    fn a_shell_from_back_then_shows_that_its_workspace_goes_on() {
        let herdr = Herdr::new();
        let with = |pane: &str, began| {
            let now = now(&herdr, "other", json!([]));
            now.shells
                .borrow_mut()
                .insert(pane.to_string(), Some(began));
            now
        };

        assert_eq!(same(&with("w2:p2", minutes_ago(61)), None), ALL);
        assert_eq!(same(&with("w2:p2", minutes_ago(59)), None), NONE);
        // That of another workspace also goes on when a new server takes over the panes.
        assert_eq!(same(&with("w1:p1", minutes_ago(61)), None), NONE);
        // It was there when somebody saw that the ids on record were right.
        let known = known("mine", None, None);
        assert_eq!(same(&with("w2:p2", minutes_ago(31)), Some(&known)), ALL);
        assert_eq!(same(&with("w2:p2", minutes_ago(29)), Some(&known)), NONE);
    }

    #[test]
    fn only_a_number_in_front_of_a_label_is_not_part_of_it() {
        assert_eq!(own_label("[12] [S-1] first"), "[S-1] first");
        for label in ["[S-1] first", "[12]", "[] first", "first [1] ", ""] {
            assert_eq!(own_label(label), label);
        }
    }

    /// If it was taken for a Herdr without anything, every item would lose its agent.
    #[test]
    fn nothing_changes_while_herdr_does_not_answer() {
        let (mut store, board, item) = linked_item();
        let dir = tempfile::tempdir().expect("a directory");
        let socket = dir.path().join("herdr.sock");
        let herdr = dir.path().join("herdr");
        TEST_HERDR_BIN.set(herdr.to_string_lossy().into_owned());
        let of_session = Herdr::in_session(&socket.to_string_lossy());
        link_in_session(&store, item.id, Some(&socket.to_string_lossy()));
        let link = |store: &Store| {
            let item = store.get_item(board.id, "S-1").expect("look up");
            item.expect("the item").workspace_id
        };

        // There is no socket, so there is nothing to tell its runs apart.
        assert_eq!(recognize(&mut store, &of_session).expect("no Herdr"), None);

        std::fs::write(&socket, "").expect("its socket");
        write_fake(&herdr, "#!/bin/sh\nexit 1\n");
        recognize(&mut store, &of_session).expect_err("it does not answer");
        assert_eq!(link(&store).as_deref(), Some("w2"));

        // A server that was killed, as when the computer starts again, leaves its socket behind.
        let ended = r#"#!/bin/sh
echo '{"error":{"code":"server_not_running","message":"no server"}}' >&2; exit 1
"#;
        write_fake(&herdr, ended);
        assert_eq!(
            recognize(&mut store, &of_session).expect("it has ended"),
            None
        );
        assert_eq!(link(&store).as_deref(), Some("w2"));

        let empty = r#"#!/bin/sh
echo "{\"result\":{\"$1s\":[]}}"
"#;
        write_fake(&herdr, empty);
        let run = recognize(&mut store, &of_session).expect("it answers");
        assert!(run.is_some());
        assert_eq!(link(&store).as_deref(), Some("gone:w2"));
    }
}
