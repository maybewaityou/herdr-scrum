//! Typed mirrors of Herdr's JSON responses.
//!
//! Not every field is consumed yet; the DTOs intentionally keep the full shape
//! so later milestones can use it without another round of API discovery.
#![allow(dead_code)]

use serde::Deserialize;
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct WorkspaceList {
    pub r#type: String,
    pub workspaces: Vec<Workspace>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct Workspace {
    pub workspace_id: String,
    pub label: Option<String>,
    pub number: Option<u64>,
    pub agent_status: Option<String>,
    pub focused: bool,
    pub pane_count: Option<u64>,
    pub tab_count: Option<u64>,
    pub active_tab_id: Option<String>,
    /// Which checkout it belongs to, for good. Herdr says so for the workspaces of worktrees and
    /// those that they are grouped with. Any other one belongs to the repository or worktree
    /// that its first tab is in at the moment.
    pub worktree: Option<Worktree>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct Worktree {
    pub checkout_path: Option<String>,
    pub is_linked_worktree: bool,
    pub repo_key: Option<String>,
    pub repo_name: Option<String>,
    pub repo_root: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct WorktreeList {
    pub r#type: String,
    pub source: Option<WorktreeSource>,
    pub worktrees: Vec<WorktreeEntry>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct WorktreeSource {
    /// Its Git directory. All checkouts of a repository have the same one.
    pub repo_key: Option<String>,
    pub repo_name: Option<String>,
    pub repo_root: Option<String>,
    pub source_checkout_path: Option<String>,
    /// The first workspace that is in the repository, and not in one of its linked worktrees.
    pub source_workspace_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct WorktreeEntry {
    pub path: String,
    pub branch: Option<String>,
    pub label: Option<String>,
    pub open_workspace_id: Option<String>,
    pub is_linked_worktree: bool,
    pub is_bare: bool,
    pub is_detached: bool,
    pub is_prunable: bool,
}

/// Response shared by `worktree create` and `worktree open`.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct WorktreeCreated {
    pub workspace: Workspace,
    pub tab: Option<TabInfo>,
    pub root_pane: Option<PaneRef>,
    pub worktree: Option<WorktreeEntry>,
    pub already_open: Option<bool>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct AgentList {
    pub r#type: String,
    pub agents: Vec<Agent>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct Agent {
    pub agent: Option<String>,
    pub name: Option<String>,
    pub display_agent: Option<String>,
    pub agent_status: Option<String>,
    pub pane_id: Option<String>,
    pub tab_id: Option<String>,
    pub workspace_id: Option<String>,
    pub cwd: Option<String>,
    pub foreground_cwd: Option<String>,
    pub terminal_title: Option<String>,
    pub terminal_title_stripped: Option<String>,
    pub focused: bool,
    pub tokens: HashMap<String, String>,
    pub agent_session: Option<AgentSession>,
}

impl Agent {
    /// The agent's status parsed into the states sync acts on.
    pub fn status(&self) -> crate::domain::AgentStatus {
        crate::domain::AgentStatus::from_field(self.agent_status.as_deref())
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct AgentSession {
    pub agent: Option<String>,
    pub kind: Option<String>,
    pub source: Option<String>,
    pub value: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct PaneRef {
    pub pane_id: String,
    pub tab_id: Option<String>,
    pub workspace_id: Option<String>,
    pub label: Option<String>,
    pub cwd: Option<String>,
    pub focused: bool,
    pub agent_status: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct PaneList {
    pub r#type: String,
    pub panes: Vec<Pane>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct Pane {
    pub pane_id: String,
    pub tab_id: Option<String>,
    pub workspace_id: Option<String>,
    pub label: Option<String>,
    /// Where its shell is now.
    pub cwd: Option<String>,
    pub focused: bool,
    pub agent_status: Option<String>,
    pub tokens: HashMap<String, String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct PaneInfo {
    pub pane: Pane,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct PaneProcessInfo {
    pub process_info: PaneProcess,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct PaneProcess {
    pub shell_pid: Option<u32>,
    pub foreground_processes: Vec<ForegroundProcess>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct ForegroundProcess {
    pub pid: u32,
}

impl PaneProcess {
    /// Whether the shell waits for a command.
    pub fn is_idle(&self) -> bool {
        let shell = self.shell_pid;
        let mut processes = self.foreground_processes.iter();
        shell.is_some() && processes.all(|process| Some(process.pid) == shell)
    }
}

/// The panes of one tab.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct PaneLayout {
    pub workspace_id: String,
    pub tab_id: String,
    /// The pane with the focus in this tab, whether or not the tab has it.
    pub focused_pane_id: String,
    /// Whether that pane fills the tab.
    pub zoomed: bool,
    pub panes: Vec<PaneLayoutPane>,
}

impl PaneLayout {
    pub fn has(&self, pane_id: &str) -> bool {
        self.panes.iter().any(|pane| pane.pane_id == pane_id)
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct PaneLayoutPane {
    pub pane_id: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct PaneLayoutInfo {
    pub layout: PaneLayout,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct PaneMoveInfo {
    pub move_result: PaneMove,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct PaneMove {
    pub changed: bool,
    /// Why nothing changed. Herdr does not treat that as an error.
    pub reason: Option<String>,
    /// The pane where it is now. In another workspace it has a new id; the old
    /// one keeps working.
    pub pane: Pane,
    /// The tab that the pane has left, unless it was the only pane there.
    pub source_layout: Option<PaneLayout>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct PluginList {
    pub plugins: Vec<Plugin>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct Plugin {
    pub source: PluginSource,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct PluginSource {
    /// Where Herdr installed the plugin. Each installation and each update gets
    /// a new directory. `None` for a linked checkout.
    pub managed_path: Option<PathBuf>,
    /// The commit that is installed there.
    pub resolved_commit: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct PluginPaneOpened {
    pub plugin_pane: PluginPane,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct PluginPane {
    pub plugin_id: String,
    pub entrypoint: String,
    pub pane: Pane,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct WorkspaceCreated {
    pub workspace: Workspace,
    pub tab: Option<TabInfo>,
    pub root_pane: PaneRef,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct TabInfo {
    pub tab_id: String,
    pub workspace_id: Option<String>,
    pub number: Option<u64>,
    pub label: Option<String>,
    pub focused: bool,
    pub pane_count: Option<u64>,
    pub agent_status: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct TabList {
    pub r#type: String,
    pub tabs: Vec<TabInfo>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct TabCreated {
    pub tab: TabInfo,
    pub root_pane: PaneRef,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct AgentResult {
    pub agent: Agent,
}

/// The JSON Herdr injects into the event hooks of a plugin.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct PluginEvent {
    pub event: String,
    pub data: PluginEventData,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct PluginEventData {
    pub pane_id: Option<String>,
    pub workspace_id: Option<String>,
    pub agent_status: Option<String>,
}

impl PluginEvent {
    pub fn from_env() -> Option<Self> {
        let raw = std::env::var("HERDR_PLUGIN_EVENT_JSON").ok()?;
        serde_json::from_str(&raw).ok()
    }
}

/// The JSON Herdr injects into plugin actions and panes.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct PluginContext {
    pub workspace_id: Option<String>,
    pub workspace_label: Option<String>,
    pub workspace_cwd: Option<String>,
    pub tab_id: Option<String>,
    pub tab_label: Option<String>,
    pub focused_pane_id: Option<String>,
    pub focused_pane_cwd: Option<String>,
    pub focused_pane_agent: Option<String>,
    pub focused_pane_status: Option<String>,
    pub invocation_source: Option<String>,
}

impl PluginContext {
    pub fn from_env() -> Option<Self> {
        let raw = crate::config::context_json()?;
        serde_json::from_str(&raw).ok()
    }
}
