//! Running the `herdr` binary: a method for each of its commands that is used here, and what can go
//! wrong with them.

use serde::de::DeserializeOwned;
use serde_json::Value;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

use super::dto::{
    Agent, AgentList, AgentResult, Pane, PaneInfo, PaneLayout, PaneLayoutInfo, PaneList, PaneMove,
    PaneMoveInfo, PaneProcess, PaneProcessInfo, Plugin, PluginList, PluginPaneOpened, TabCreated,
    TabList, WorkspaceCreated, WorkspaceList, WorktreeCreated, WorktreeList,
};
use crate::config;
use crate::process::output_within;

/// Read-only calls answer quickly; a wedged server must not freeze the TUI.
///
/// Tests are more patient, and so is the debug build that the integration tests run: on
/// a busy machine their fake `herdr` can take seconds to answer.
const READ_TIMEOUT: Duration = {
    let is_run_by_tests = cfg!(any(test, debug_assertions));
    Duration::from_secs(if is_run_by_tests { 30 } else { 3 })
};
/// Creating workspaces, tabs and worktrees or starting an agent can legitimately take a while.
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(90);
/// How long the shell of a new pane may take to run its startup files.
const SHELL_READY_TIMEOUT: Duration = Duration::from_secs(15);
const SHELL_READY_POLL: Duration = Duration::from_millis(100);

#[cfg(not(test))]
fn read_timeout() -> Duration {
    READ_TIMEOUT
}

#[cfg(test)]
fn read_timeout() -> Duration {
    TEST_READ_TIMEOUT.get()
}

#[cfg(test)]
thread_local! {
    /// A test in which Herdr hangs sets a shorter one for its own thread.
    pub static TEST_READ_TIMEOUT: std::cell::Cell<Duration> =
        const { std::cell::Cell::new(READ_TIMEOUT) };
}

/// Whether the call may take as long as [`WRITE_TIMEOUT`].
fn takes_long(args: &[&str]) -> bool {
    let action = args.get(1).copied();
    matches!(
        (args.first().copied(), action),
        (Some("agent"), Some("start" | "prompt" | "wait"))
            | (Some("workspace" | "tab"), Some("create"))
            | (Some("worktree"), Some("create" | "open"))
            | (Some("plugin"), Some("pane"))
    )
}

/// What the workspace of a worktree is grouped with. Herdr takes one or the other.
#[derive(Debug, Clone, Copy)]
pub enum WorktreeParent<'a> {
    /// The first workspace of the repository in this directory. Without any, Herdr opens one
    /// that is called like the directory.
    Repository(&'a Path),
    /// This one, which has to be in the repository.
    Workspace(&'a str),
}

impl WorktreeParent<'_> {
    fn args(&self) -> [String; 2] {
        match self {
            Self::Repository(cwd) => ["--cwd".to_string(), cwd.to_string_lossy().into_owned()],
            Self::Workspace(id) => ["--workspace".to_string(), id.to_string()],
        }
    }
}

#[derive(Debug, Clone)]
pub struct Herdr {
    bin: String,
    /// The socket of the session to ask, if that is not the one of this process.
    session: Option<String>,
    read_timeout: Duration,
}

impl Default for Herdr {
    fn default() -> Self {
        Self::new()
    }
}

impl Herdr {
    pub fn new() -> Self {
        Self {
            bin: config::herdr_bin_path(),
            session: None,
            read_timeout: read_timeout(),
        }
    }

    /// The session that listens on `socket`, whichever one this process belongs to.
    pub fn in_session(socket: &str) -> Self {
        Self {
            session: Some(socket.to_string()),
            ..Self::new()
        }
    }

    /// The socket of the session that this asks.
    pub fn socket(&self) -> PathBuf {
        let own = || config::socket_path();
        self.session.as_ref().map_or_else(own, PathBuf::from)
    }

    /// What tells the run of the server that this asks from the ones before and after it. `None`
    /// if it cannot be seen from here.
    ///
    /// Every server makes its socket anew, also one that gets the panes of the one before it, as
    /// during an update. Herdr itself has nothing that says when it has started.
    pub fn run(&self) -> Option<String> {
        // Unit tests may run inside Herdr, whose socket has nothing to do with them.
        if cfg!(test) && self.session.is_none() {
            return None;
        }
        let socket = std::fs::metadata(self.socket()).ok()?;
        let (inode, secs, nanos) = (socket.ino(), socket.mtime(), socket.mtime_nsec());
        Some(format!("{inode}:{secs}.{nanos:09}"))
    }

    pub(super) fn bin(&self) -> &str {
        &self.bin
    }

    /// Have `command` ask the session of this client.
    pub(super) fn choose_session(&self, command: &mut Command) {
        if let Some(socket) = &self.session {
            command.env("HERDR_SOCKET_PATH", socket);
        }
    }

    #[cfg(test)]
    pub(super) fn at(bin: &str) -> Self {
        Self {
            bin: bin.to_string(),
            ..Self::new()
        }
    }

    pub fn version(&self) -> Result<String, HerdrError> {
        let output = self.run_output(&["--version"], self.read_timeout)?;

        if !output.status.success() {
            return Err(HerdrError::Command {
                command: format!("{} --version", self.bin),
                status: output.status.to_string(),
                message: error_message(&output.stdout, &output.stderr),
            });
        }

        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }

    pub fn workspaces(&self) -> Result<WorkspaceList, HerdrError> {
        self.run_json(&["workspace", "list"])
    }

    pub fn agents(&self) -> Result<AgentList, HerdrError> {
        self.run_json(&["agent", "list"])
    }

    pub fn workspace_create(
        &self,
        cwd: &Path,
        label: &str,
    ) -> Result<WorkspaceCreated, HerdrError> {
        let cwd = cwd.to_string_lossy().to_string();
        self.run_json(&[
            "workspace",
            "create",
            "--cwd",
            &cwd,
            "--label",
            label,
            "--no-focus",
        ])
    }

    pub fn workspace_rename(&self, workspace_id: &str, label: &str) -> Result<(), HerdrError> {
        self.run_ok(&["workspace", "rename", workspace_id, label])
    }

    pub fn workspace_focus(&self, workspace_id: &str) -> Result<(), HerdrError> {
        self.run_ok(&["workspace", "focus", workspace_id])
    }

    pub fn workspace_close(&self, workspace_id: &str) -> Result<(), HerdrError> {
        self.run_ok(&["workspace", "close", workspace_id])
    }

    /// Create a tab in an existing workspace and return its root pane.
    pub fn tab_create(
        &self,
        workspace_id: &str,
        cwd: &Path,
        label: &str,
    ) -> Result<TabCreated, HerdrError> {
        let cwd = cwd.to_string_lossy().to_string();
        self.run_json(&[
            "tab",
            "create",
            "--workspace",
            workspace_id,
            "--cwd",
            &cwd,
            "--label",
            label,
            "--no-focus",
        ])
    }

    pub fn tabs(&self, workspace_id: &str) -> Result<TabList, HerdrError> {
        self.run_json(&["tab", "list", "--workspace", workspace_id])
    }

    /// List the Git worktrees known for the repository at `cwd`. The source is the first
    /// workspace of that repository, if it has any.
    pub fn worktree_list(&self, cwd: &Path) -> Result<WorktreeList, HerdrError> {
        let cwd = cwd.to_string_lossy().to_string();
        self.run_json(&["worktree", "list", "--cwd", &cwd])
    }

    /// The same for the repository that a workspace is in. The source is that workspace, unless
    /// it is the one of a linked worktree. Refused if it is in no repository.
    pub fn worktree_list_of(&self, workspace_id: &str) -> Result<WorktreeList, HerdrError> {
        self.run_json(&["worktree", "list", "--workspace", workspace_id])
    }

    /// Create a worktree checkout and open it as a Herdr workspace.
    ///
    /// When `branch` already exists locally, Herdr checks it out instead of
    /// creating a new branch from `HEAD`.
    pub fn worktree_create(
        &self,
        parent: WorktreeParent<'_>,
        branch: &str,
        base: Option<&str>,
        label: &str,
    ) -> Result<WorktreeCreated, HerdrError> {
        let [option, parent] = parent.args();
        let mut args = vec!["worktree", "create", &option, &parent, "--branch", branch];
        if let Some(base) = base {
            args.extend(["--base", base]);
        }
        args.extend(["--label", label, "--no-focus"]);
        self.run_json(&args)
    }

    /// Open an existing worktree checkout as a workspace. If it has one, this only gives that
    /// the new label, and returns its first tab, whatever goes on in there.
    pub fn worktree_open(
        &self,
        parent: WorktreeParent<'_>,
        path: &str,
        label: &str,
        focus: bool,
    ) -> Result<WorktreeCreated, HerdrError> {
        let [option, parent] = parent.args();
        self.run_json(&[
            "worktree",
            "open",
            &option,
            &parent,
            "--path",
            path,
            "--label",
            label,
            if focus { "--focus" } else { "--no-focus" },
        ])
    }

    /// Focus a tab, switching to its workspace.
    pub fn tab_focus(&self, tab_id: &str) -> Result<(), HerdrError> {
        self.run_ok(&["tab", "focus", tab_id])
    }

    pub fn tab_close(&self, tab_id: &str) -> Result<(), HerdrError> {
        self.run_ok(&["tab", "close", tab_id])
    }

    pub fn tab_rename(&self, tab_id: &str, label: &str) -> Result<(), HerdrError> {
        self.run_ok(&["tab", "rename", tab_id, label])
    }

    /// Start an agent. Native arguments are passed after `--` so they reach
    /// the agent binary instead of being parsed by herdr.
    ///
    /// The pane was usually created a moment ago. While its shell is still
    /// running a command from a startup file, Herdr refuses with
    /// `agent_pane_busy` and types nothing, so ask again until it is ready.
    pub fn agent_start(
        &self,
        name: &str,
        kind: &str,
        pane_id: &str,
        agent_args: &[String],
    ) -> Result<Agent, HerdrError> {
        self.agent_start_within(name, kind, pane_id, agent_args, SHELL_READY_TIMEOUT)
    }

    fn agent_start_within(
        &self,
        name: &str,
        kind: &str,
        pane_id: &str,
        agent_args: &[String],
        shell_ready: Duration,
    ) -> Result<Agent, HerdrError> {
        let mut args = vec![
            "agent".to_string(),
            "start".to_string(),
            name.to_string(),
            "--kind".to_string(),
            kind.to_string(),
            "--pane".to_string(),
            pane_id.to_string(),
        ];
        if !agent_args.is_empty() {
            args.push("--".to_string());
            args.extend(agent_args.iter().cloned());
        }
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let deadline = Instant::now() + shell_ready;
        loop {
            match self.run_json::<AgentResult>(&refs) {
                Err(error) if error.is_pane_busy() && Instant::now() < deadline => {
                    std::thread::sleep(SHELL_READY_POLL);
                }
                result => return Ok(result?.agent),
            }
        }
    }

    /// Whether an agent comes to wait for an answer within `time`. Returns as soon
    /// as it does.
    pub fn agent_blocks_within(&self, target: &str, time: Duration) -> Result<bool, HerdrError> {
        let time = time.as_millis().to_string();
        let args = [
            "agent",
            "wait",
            target,
            "--until",
            "blocked",
            "--timeout",
            &time,
        ];
        match self.run_ok(&args) {
            Ok(()) => Ok(true),
            Err(error) if error.code() == Some("timeout") => Ok(false),
            Err(error) => Err(error),
        }
    }

    pub fn agent_prompt(&self, target: &str, text: &str) -> Result<Agent, HerdrError> {
        let result: AgentResult = self.run_json(&["agent", "prompt", target, text])?;
        Ok(result.agent)
    }

    /// Read the agent's recent terminal output as plain text.
    pub fn agent_read(&self, target: &str, lines: u32) -> Result<String, HerdrError> {
        let lines = lines.to_string();
        self.run_text(
            &[
                "agent", "read", target, "--lines", &lines, "--format", "text",
            ],
            READ_TIMEOUT,
        )
    }

    /// Focus a running agent, given its name or its pane.
    pub fn agent_focus(&self, target: &str) -> Result<(), HerdrError> {
        self.run_ok(&["agent", "focus", target])
    }

    pub fn panes(&self) -> Result<PaneList, HerdrError> {
        self.run_json(&["pane", "list"])
    }

    pub fn pane(&self, pane_id: &str) -> Result<Pane, HerdrError> {
        let info: PaneInfo = self.run_json(&["pane", "get", pane_id])?;
        Ok(info.pane)
    }

    /// What runs in the foreground of a pane.
    pub fn pane_process(&self, pane_id: &str) -> Result<PaneProcess, HerdrError> {
        let info: PaneProcessInfo = self.run_json(&["pane", "process-info", "--pane", pane_id])?;
        Ok(info.process_info)
    }

    /// The last `lines` lines in a pane as plain text.
    pub fn pane_read(&self, pane_id: &str, lines: u32) -> Result<String, HerdrError> {
        let lines = lines.to_string();
        self.run_text(
            &[
                "pane", "read", pane_id, "--source", "recent", "--lines", &lines,
            ],
            self.read_timeout,
        )
    }

    /// The panes of the tab that `pane_id` is in.
    pub fn pane_layout(&self, pane_id: &str) -> Result<PaneLayout, HerdrError> {
        let info: PaneLayoutInfo = self.run_json(&["pane", "layout", "--pane", pane_id])?;
        Ok(info.layout)
    }

    /// Move a pane next to `beside` in another tab, and show it to the user.
    ///
    /// Refused while a pane in either tab is zoomed.
    pub fn pane_move_beside(
        &self,
        pane_id: &str,
        tab_id: &str,
        beside: &str,
    ) -> Result<PaneMove, HerdrError> {
        self.pane_move(&[
            "pane",
            "move",
            pane_id,
            "--tab",
            tab_id,
            "--target-pane",
            beside,
            "--split",
            "right",
            "--focus",
        ])
    }

    /// Move a pane to a new tab of `workspace_id`, or of a new workspace, that is
    /// called `label`. With `focus` the user is taken there.
    ///
    /// Refused while a pane in its tab is zoomed.
    pub fn pane_move_to_new_tab(
        &self,
        pane_id: &str,
        workspace_id: Option<&str>,
        label: &str,
        focus: bool,
    ) -> Result<PaneMove, HerdrError> {
        let mut args = vec!["pane", "move", pane_id];
        match workspace_id {
            Some(workspace) => args.extend(["--new-tab", "--workspace", workspace]),
            None => args.push("--new-workspace"),
        }
        args.extend(["--label", label]);
        args.push(if focus { "--focus" } else { "--no-focus" });
        self.pane_move(&args)
    }

    /// Herdr calls it a success when it refuses to move a pane.
    fn pane_move(&self, args: &[&str]) -> Result<PaneMove, HerdrError> {
        let info: PaneMoveInfo = self.run_json(args)?;
        let moved = info.move_result;
        if !moved.changed {
            return Err(HerdrError::Refused {
                command: format!("{} {}", self.bin, args.join(" ")),
                reason: moved
                    .reason
                    .unwrap_or_else(|| "no reason given".to_string()),
            });
        }
        Ok(moved)
    }

    /// This plugin as it is installed now, `None` if it is not. While an update
    /// is being built, that is still the version before it.
    pub fn own_plugin(&self) -> Result<Option<Plugin>, HerdrError> {
        let list: PluginList =
            self.run_json(&["plugin", "list", "--plugin", config::PLUGIN_ID, "--json"])?;
        Ok(list.plugins.into_iter().next())
    }

    /// Open one of this plugin's panes, where its manifest entry places it, with
    /// `env` added to its environment.
    pub fn plugin_pane_open(
        &self,
        entrypoint: &str,
        cwd: &Path,
        env: &[(&str, &str)],
    ) -> Result<PluginPaneOpened, HerdrError> {
        let cwd = cwd.to_string_lossy();
        let env: Vec<String> = env
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        let mut args = vec![
            "plugin",
            "pane",
            "open",
            "--plugin",
            config::PLUGIN_ID,
            "--entrypoint",
            entrypoint,
            "--cwd",
            &cwd,
        ];
        for variable in &env {
            args.extend(["--env", variable]);
        }
        self.run_json(&args)
    }

    /// Type a command into a pane's shell and run it. Unlike an agent, it does not
    /// need the shell to be ready: the terminal keeps the input until then.
    pub fn pane_run(&self, pane_id: &str, command: &str) -> Result<(), HerdrError> {
        self.run_ok(&["pane", "run", pane_id, command])
    }

    /// Give a plugin pane the focus. What the user sees stays on the tab it was
    /// on; only [`Self::tab_focus`] switches that.
    pub fn plugin_pane_focus(&self, pane_id: &str) -> Result<(), HerdrError> {
        self.run_ok(&["plugin", "pane", "focus", pane_id])
    }

    /// Let a pane fill its tab, or show it next to the others again.
    ///
    /// Either way it also gets the focus, even if its zoom does not change. The
    /// user keeps seeing the tab they are on, as with [`Self::plugin_pane_focus`].
    pub fn pane_zoom(&self, pane_id: &str, on: bool) -> Result<(), HerdrError> {
        let mode = if on { "--on" } else { "--off" };
        self.run_ok(&["pane", "zoom", pane_id, mode])
    }

    pub fn pane_close(&self, pane_id: &str) -> Result<(), HerdrError> {
        self.run_ok(&["pane", "close", pane_id])
    }

    /// Set a token that stays for as long as the pane does.
    pub fn pane_set_token(&self, pane_id: &str, name: &str, value: &str) -> Result<(), HerdrError> {
        let token = format!("{name}={value}");
        self.run_ok(&[
            "pane",
            "report-metadata",
            pane_id,
            "--source",
            config::PLUGIN_ID,
            "--token",
            &token,
        ])
    }

    pub fn workspace_report_metadata(
        &self,
        workspace_id: &str,
        tokens: &[(&str, &str)],
    ) -> Result<(), HerdrError> {
        self.report_metadata("workspace", workspace_id, tokens)
    }

    pub fn pane_report_metadata(
        &self,
        pane_id: &str,
        tokens: &[(&str, &str)],
    ) -> Result<(), HerdrError> {
        self.report_metadata("pane", pane_id, tokens)
    }

    pub fn workspace_clear_metadata(
        &self,
        workspace_id: &str,
        keys: &[&str],
    ) -> Result<(), HerdrError> {
        self.clear_metadata("workspace", workspace_id, keys)
    }

    pub fn pane_clear_metadata(&self, pane_id: &str, keys: &[&str]) -> Result<(), HerdrError> {
        self.clear_metadata("pane", pane_id, keys)
    }

    fn report_metadata(
        &self,
        kind: &str,
        id: &str,
        tokens: &[(&str, &str)],
    ) -> Result<(), HerdrError> {
        let mut args = vec![
            kind.to_string(),
            "report-metadata".to_string(),
            id.to_string(),
            "--source".to_string(),
            config::PLUGIN_ID.to_string(),
            "--ttl-ms".to_string(),
            "600000".to_string(),
        ];
        for (name, value) in tokens {
            args.push("--token".to_string());
            args.push(format!("{name}={value}"));
        }
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        self.run_ok(&refs)
    }

    fn clear_metadata(&self, kind: &str, id: &str, keys: &[&str]) -> Result<(), HerdrError> {
        for key in keys {
            let args = [
                kind,
                "report-metadata",
                id,
                "--source",
                config::PLUGIN_ID,
                "--clear-token",
                key,
            ];
            self.run_ok(&args)?;
        }
        Ok(())
    }

    fn timeout_for(&self, args: &[&str]) -> Duration {
        if takes_long(args) {
            WRITE_TIMEOUT
        } else {
            self.read_timeout
        }
    }

    fn run_output(&self, args: &[&str], timeout: Duration) -> Result<Output, HerdrError> {
        let mut command = Command::new(&self.bin);
        self.choose_session(&mut command);
        output_within(command.args(args), timeout)?.ok_or_else(|| HerdrError::Timeout {
            command: format!("{} {}", self.bin, args.join(" ")),
            secs: timeout.as_secs(),
        })
    }

    fn run_ok(&self, args: &[&str]) -> Result<(), HerdrError> {
        let output = self.run_output(args, self.timeout_for(args))?;

        if !output.status.success() {
            return Err(HerdrError::Command {
                command: format!("{} {}", self.bin, args.join(" ")),
                status: output.status.to_string(),
                message: error_message(&output.stdout, &output.stderr),
            });
        }

        Ok(())
    }

    fn run_text(&self, args: &[&str], timeout: Duration) -> Result<String, HerdrError> {
        let output = self.run_output(args, timeout)?;
        if !output.status.success() {
            return Err(HerdrError::Command {
                command: format!("{} {}", self.bin, args.join(" ")),
                status: output.status.to_string(),
                message: error_message(&output.stdout, &output.stderr),
            });
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    fn run_json<T: DeserializeOwned>(&self, args: &[&str]) -> Result<T, HerdrError> {
        let output = self.run_output(args, self.timeout_for(args))?;

        let stdout = String::from_utf8_lossy(&output.stdout);

        if !output.status.success() {
            return Err(HerdrError::Command {
                command: format!("{} {}", self.bin, args.join(" ")),
                status: output.status.to_string(),
                message: error_message(&output.stdout, &output.stderr),
            });
        }

        let value: Value = serde_json::from_str(stdout.trim()).map_err(HerdrError::Json)?;
        let result = value
            .get("result")
            .ok_or(HerdrError::MissingResult)?
            .clone();
        serde_json::from_value(result).map_err(HerdrError::Json)
    }
}

pub(super) fn error_message(stdout: &[u8], stderr: &[u8]) -> String {
    for raw in [stderr, stdout] {
        let text = String::from_utf8_lossy(raw);
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        if let Ok(value) = serde_json::from_str::<Value>(text)
            && let Some(error) = value.get("error")
        {
            let code = error.get("code").and_then(Value::as_str).unwrap_or("error");
            let message = error.get("message").and_then(Value::as_str).unwrap_or("");
            return format!("{code}: {message}");
        }
        return text.to_string();
    }
    "no error output".to_string()
}

#[derive(Debug, thiserror::Error)]
pub enum HerdrError {
    #[error("failed to run herdr: {0}")]
    Spawn(#[from] std::io::Error),

    #[error("`{command}` failed ({status}): {message}")]
    Command {
        command: String,
        status: String,
        message: String,
    },

    #[error("`{command}` changed nothing: {reason}")]
    Refused { command: String, reason: String },

    #[error("invalid herdr JSON: {0}")]
    Json(#[from] serde_json::Error),

    #[error("herdr response is missing `result`")]
    MissingResult,

    #[error("`{command}` timed out after {secs}s")]
    Timeout { command: String, secs: u64 },
}

impl HerdrError {
    fn is_pane_busy(&self) -> bool {
        self.code() == Some("agent_pane_busy")
    }

    /// What the command names does not exist (any more). Other errors say
    /// nothing about that.
    pub fn is_not_found(&self) -> bool {
        self.code().is_some_and(|code| code.ends_with("_not_found"))
    }

    /// Nobody has started Herdr, or not the session this process belongs to.
    pub fn is_not_running(&self) -> bool {
        self.code() == Some("server_not_running")
    }

    /// Whether the same call may work a little later: Herdr is busy or did not answer in time.
    pub fn is_temporary(&self) -> bool {
        match self {
            Self::Timeout { .. } => true,
            Self::Command { .. } => matches!(self.code(), Some("busy" | "timeout")),
            _ => false,
        }
    }

    pub fn is_not_git(&self) -> bool {
        self.code() == Some("not_git_worktree")
    }

    /// Git has failed to list the worktrees, as it does in a directory that is gone. For a moment
    /// it also does while it creates another one.
    pub fn is_worktree_list_failure(&self) -> bool {
        self.code() == Some("worktree_list_failed")
    }

    /// The code that [`error_message`] puts in front of Herdr's own errors.
    fn code(&self) -> Option<&str> {
        match self {
            Self::Command { message, .. } => message.split_once(": ").map(|(code, _)| code),
            _ => None,
        }
    }

    /// Whether Herdr refused a prompt because the agent waits for an answer.
    pub fn is_agent_blocked(&self) -> bool {
        matches!(self, Self::Command { message, .. } if message.starts_with("agent_blocked"))
    }

    /// Whether an agent did not get through its start because it waits for an answer.
    /// It is still there. The code alone does not say that.
    pub fn is_blocked_at_start(&self) -> bool {
        self.code() == Some("agent_not_ready")
            && matches!(self, Self::Command { message, .. } if message.contains("is blocked"))
    }

    /// The error without the command line, which for a prompt holds all of its
    /// text.
    pub fn reason(&self) -> String {
        match self {
            Self::Command { message, .. } => message.clone(),
            Self::Refused { reason, .. } => reason.clone(),
            Self::Timeout { secs, .. } => format!("herdr did not answer within {secs}s"),
            _ => self.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fake::write_fake;
    use crate::test_script::for_at_most;
    use std::path::Path;

    fn script(dir: &Path, body: &str) -> String {
        let path = dir.join("herdr");
        write_fake(&path, body);
        path.to_string_lossy().into_owned()
    }

    #[test]
    fn only_busy_and_timeouts_are_temporary() {
        let command = |code: &str| HerdrError::Command {
            command: "herdr agent list".to_string(),
            status: "exit status: 1".to_string(),
            message: format!("{code}: try again"),
        };
        assert!(command("busy").is_temporary());
        assert!(command("timeout").is_temporary());
        let timed_out = HerdrError::Timeout {
            command: "herdr agent list".to_string(),
            secs: 3,
        };
        assert!(timed_out.is_temporary());
        for code in ["server_not_running", "unexpected", "agent_pane_busy"] {
            assert!(!command(code).is_temporary(), "{code}");
        }
        assert!(!HerdrError::MissingResult.is_temporary());
    }

    #[test]
    fn run_output_times_out_a_hung_command() {
        let temp = tempfile::tempdir().expect("tempdir");
        let slow = for_at_most(60, temp.path());
        let hung = format!("#!/bin/sh\n{slow}\n");
        let herdr = Herdr {
            bin: script(temp.path(), &hung),
            ..Herdr::new()
        };

        let error = herdr
            .run_output(&["agent", "list"], Duration::from_millis(200))
            .expect_err("must time out");
        assert!(matches!(error, HerdrError::Timeout { .. }));
    }

    #[test]
    fn run_output_drains_large_stdout() {
        let temp = tempfile::tempdir().expect("tempdir");
        let herdr = Herdr {
            bin: script(
                temp.path(),
                "#!/bin/sh\nhead -c 200000 /dev/zero | tr '\\0' x\n",
            ),
            ..Herdr::new()
        };

        let output = herdr
            .run_output(&["agent", "list"], Duration::from_secs(10))
            .expect("output");
        assert!(output.status.success());
        assert_eq!(output.stdout.len(), 200_000);
    }

    /// A herdr that answers `agent start` with `error` for the first `failures`
    /// calls, and counts every call in `calls`.
    fn herdr_failing_first(dir: &Path, failures: u32, error: &str) -> Herdr {
        let body = format!(
            r#"#!/bin/sh
echo x >> '{calls}'
if [ "$(wc -l < '{calls}')" -le {failures} ]; then
  echo '{{"error":{{"code":"{error}","message":"no"}}}}' >&2
  exit 1
fi
echo '{{"result":{{"agent":{{"agent":"claude","name":"a","pane_id":"w1:p1","agent_status":"idle"}}}}}}'
"#,
            calls = dir.join("calls").display()
        );
        Herdr {
            bin: script(dir, &body),
            ..Herdr::new()
        }
    }

    fn calls(dir: &Path) -> usize {
        std::fs::read_to_string(dir.join("calls"))
            .expect("calls")
            .lines()
            .count()
    }

    #[test]
    fn agent_start_waits_for_a_new_panes_shell() {
        let temp = tempfile::tempdir().expect("tempdir");
        let herdr = herdr_failing_first(temp.path(), 2, "agent_pane_busy");

        // More time than any machine needs, so that load cannot end the wait.
        let agent = herdr
            .agent_start_within("a", "claude", "w1:p1", &[], Duration::from_secs(600))
            .expect("starts once the shell is ready");

        assert_eq!(agent.pane_id.as_deref(), Some("w1:p1"));
        assert_eq!(calls(temp.path()), 3);
    }

    #[test]
    fn agent_start_gives_up_on_a_pane_that_stays_busy() {
        let temp = tempfile::tempdir().expect("tempdir");
        let herdr = herdr_failing_first(temp.path(), u32::MAX, "agent_pane_busy");

        // The time is up after the first answer, however long that took.
        let error = herdr
            .agent_start_within("a", "claude", "w1:p1", &[], Duration::ZERO)
            .expect_err("stays busy");

        assert!(error.to_string().contains("agent_pane_busy"), "{error}");
        assert_eq!(calls(temp.path()), 1);
    }

    /// Anything else may have reached the pane already; asking again could start
    /// a second agent.
    #[test]
    fn agent_start_does_not_repeat_other_failures() {
        let temp = tempfile::tempdir().expect("tempdir");
        let herdr = herdr_failing_first(temp.path(), 1, "timeout");

        let error = herdr
            .agent_start("a", "claude", "w1:p1", &[])
            .expect_err("fails at once");

        assert!(error.to_string().contains("timeout"), "{error}");
        assert_eq!(calls(temp.path()), 1);
    }

    #[test]
    fn a_plugin_pane_gets_its_environment_unchanged() {
        let temp = tempfile::tempdir().expect("tempdir");
        let args = temp.path().join("args");
        let herdr = Herdr {
            bin: script(
                temp.path(),
                &format!(
                    r#"#!/bin/sh
printf '%s\n' "$@" > '{}'
echo '{{"result":{{"plugin_pane":{{"entrypoint":"diff","pane":{{"pane_id":"w1:p2"}}}}}}}}'
"#,
                    args.display()
                ),
            ),
            ..Herdr::new()
        };

        let opened = herdr
            .plugin_pane_open("diff", Path::new("/work tree"), &[("RUN", "a 'b' $c=d")])
            .expect("opens");

        assert_eq!(opened.plugin_pane.pane.pane_id, "w1:p2");
        let args = std::fs::read_to_string(args).expect("args");
        let expected = format!(
            "plugin\npane\nopen\n--plugin\n{}\n--entrypoint\ndiff\n--cwd\n/work tree\n--env\nRUN=a 'b' $c=d\n",
            config::PLUGIN_ID
        );
        assert_eq!(args, expected);
    }

    #[test]
    fn timeout_for_classifies_write_commands() {
        let herdr = Herdr::new();
        let timeout_for = |args: &[&str]| herdr.timeout_for(args);
        assert_eq!(timeout_for(&["agent", "start"]), WRITE_TIMEOUT);
        assert_eq!(timeout_for(&["agent", "prompt"]), WRITE_TIMEOUT);
        assert_eq!(timeout_for(&["agent", "wait"]), WRITE_TIMEOUT);
        assert_eq!(timeout_for(&["workspace", "create"]), WRITE_TIMEOUT);
        assert_eq!(timeout_for(&["tab", "create"]), WRITE_TIMEOUT);
        assert_eq!(timeout_for(&["agent", "list"]), READ_TIMEOUT);
        assert_eq!(timeout_for(&["workspace", "list"]), READ_TIMEOUT);
        assert_eq!(timeout_for(&["plugin", "list"]), READ_TIMEOUT);
        assert_eq!(timeout_for(&["--version"]), READ_TIMEOUT);
    }
}
