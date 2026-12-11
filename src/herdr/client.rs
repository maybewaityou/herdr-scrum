use serde::de::DeserializeOwned;
use serde_json::Value;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use super::dto::{
    Agent, AgentList, AgentResult, TabCreated, WorkspaceCreated, WorkspaceList, WorktreeCreated,
    WorktreeList,
};
use crate::config;

/// Read-only calls answer quickly; a wedged server must not freeze the TUI.
const READ_TIMEOUT: Duration = Duration::from_secs(3);
/// Creating workspaces/tabs or starting an agent can legitimately take a
/// while (the README documents up to 30 s for an agent start).
const WRITE_TIMEOUT: Duration = Duration::from_secs(90);

fn timeout_for(args: &[&str]) -> Duration {
    let action = args.get(1).copied();
    let long = matches!(
        (args.first().copied(), action),
        (Some("agent"), Some("start" | "prompt"))
            | (Some("workspace" | "tab"), Some("create"))
            | (Some("worktree"), Some("create" | "open" | "remove"))
    );
    if long { WRITE_TIMEOUT } else { READ_TIMEOUT }
}

fn read_all(mut pipe: impl Read) -> std::io::Result<Vec<u8>> {
    let mut buffer = Vec::new();
    pipe.read_to_end(&mut buffer)?;
    Ok(buffer)
}

#[derive(Debug, Clone)]
pub struct Herdr {
    bin: String,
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
        }
    }

    pub fn version(&self) -> Result<String, HerdrError> {
        let output = self.run_output(&["--version"], READ_TIMEOUT)?;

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

    /// List the Git worktrees known for the repository at `cwd`.
    pub fn worktree_list(&self, cwd: &Path) -> Result<WorktreeList, HerdrError> {
        let cwd = cwd.to_string_lossy().to_string();
        self.run_json(&["worktree", "list", "--cwd", &cwd])
    }

    /// Create a worktree checkout and open it as a Herdr workspace.
    ///
    /// When `branch` already exists locally, Herdr checks it out instead of
    /// creating a new branch from `HEAD`.
    pub fn worktree_create(
        &self,
        cwd: &Path,
        branch: &str,
        label: &str,
    ) -> Result<WorktreeCreated, HerdrError> {
        let cwd = cwd.to_string_lossy().to_string();
        self.run_json(&[
            "worktree",
            "create",
            "--cwd",
            &cwd,
            "--branch",
            branch,
            "--label",
            label,
            "--no-focus",
        ])
    }

    /// Open an existing worktree checkout as a workspace.
    pub fn worktree_open(
        &self,
        cwd: &Path,
        path: &str,
        label: &str,
    ) -> Result<WorktreeCreated, HerdrError> {
        let cwd = cwd.to_string_lossy().to_string();
        self.run_json(&[
            "worktree",
            "open",
            "--cwd",
            &cwd,
            "--path",
            path,
            "--label",
            label,
            "--no-focus",
        ])
    }

    /// Close a worktree workspace and remove its checkout.
    ///
    /// Herdr owns the Git worktree here: when it succeeds, callers verify the
    /// path is gone before falling back to `git worktree remove`.
    pub fn worktree_remove(&self, workspace_id: &str) -> Result<(), HerdrError> {
        self.run_ok(&["worktree", "remove", "--workspace", workspace_id])
    }

    pub fn tab_close(&self, tab_id: &str) -> Result<(), HerdrError> {
        self.run_ok(&["tab", "close", tab_id])
    }

    pub fn tab_rename(&self, tab_id: &str, label: &str) -> Result<(), HerdrError> {
        self.run_ok(&["tab", "rename", tab_id, label])
    }

    /// Start an agent. Native arguments are passed after `--` so they reach
    /// the agent binary instead of being parsed by herdr.
    pub fn agent_start(
        &self,
        name: &str,
        kind: &str,
        pane_id: &str,
        agent_args: &[String],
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
        let result: AgentResult = self.run_json(&refs)?;
        Ok(result.agent)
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

    pub fn agent_focus(&self, target: &str) -> Result<(), HerdrError> {
        self.run_ok(&["agent", "focus", target])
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

    fn run_output(&self, args: &[&str], timeout: Duration) -> Result<Output, HerdrError> {
        let mut child = Command::new(&self.bin)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(HerdrError::Spawn)?;

        let stdout = child.stdout.take().ok_or_else(|| {
            HerdrError::Spawn(std::io::Error::other("stdout pipe was not captured"))
        })?;
        let stderr = child.stderr.take().ok_or_else(|| {
            HerdrError::Spawn(std::io::Error::other("stderr pipe was not captured"))
        })?;

        // Drain both pipes concurrently; `Command::output()` would block on a
        // child that fills a pipe, and there would be no way to time it out.
        let stdout_reader = std::thread::spawn(move || read_all(stdout));
        let stderr_reader = std::thread::spawn(move || read_all(stderr));

        let deadline = Instant::now() + timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        // Do not join: a grandchild could still hold the write
                        // end. Dropping detaches the readers; they exit when
                        // the pipes close.
                        drop(stdout_reader);
                        drop(stderr_reader);
                        return Err(HerdrError::Timeout {
                            command: format!("{} {}", self.bin, args.join(" ")),
                            secs: timeout.as_secs(),
                        });
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(source) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    drop(stdout_reader);
                    drop(stderr_reader);
                    return Err(HerdrError::Spawn(source));
                }
            }
        };

        let stdout = stdout_reader
            .join()
            .map_err(|_| HerdrError::Spawn(std::io::Error::other("stdout reader panicked")))?
            .map_err(HerdrError::Spawn)?;
        let stderr = stderr_reader
            .join()
            .map_err(|_| HerdrError::Spawn(std::io::Error::other("stderr reader panicked")))?
            .map_err(HerdrError::Spawn)?;

        Ok(Output {
            status,
            stdout,
            stderr,
        })
    }

    fn run_ok(&self, args: &[&str]) -> Result<(), HerdrError> {
        let output = self.run_output(args, timeout_for(args))?;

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
        let output = self.run_output(args, timeout_for(args))?;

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

fn error_message(stdout: &[u8], stderr: &[u8]) -> String {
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

    #[error("invalid herdr JSON: {0}")]
    Json(#[from] serde_json::Error),

    #[error("herdr response is missing `result`")]
    MissingResult,

    #[error("`{command}` timed out after {secs}s")]
    Timeout { command: String, secs: u64 },
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    fn script(dir: &Path, body: &str) -> String {
        let path = dir.join("herdr");
        std::fs::write(&path, body).expect("write script");
        let mut permissions = std::fs::metadata(&path).expect("stat").permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&path, permissions).expect("chmod");
        path.to_string_lossy().into_owned()
    }

    #[test]
    fn run_output_times_out_a_hung_command() {
        let temp = tempfile::tempdir().expect("tempdir");
        let herdr = Herdr {
            bin: script(temp.path(), "#!/bin/sh\nsleep 30\n"),
        };

        let started = std::time::Instant::now();
        let error = herdr
            .run_output(&["agent", "list"], Duration::from_millis(200))
            .expect_err("must time out");
        assert!(matches!(error, HerdrError::Timeout { .. }));
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn run_output_drains_large_stdout() {
        let temp = tempfile::tempdir().expect("tempdir");
        let herdr = Herdr {
            bin: script(
                temp.path(),
                "#!/bin/sh\nhead -c 200000 /dev/zero | tr '\\0' x\n",
            ),
        };

        let output = herdr
            .run_output(&["agent", "list"], Duration::from_secs(10))
            .expect("output");
        assert!(output.status.success());
        assert_eq!(output.stdout.len(), 200_000);
    }

    #[test]
    fn timeout_for_classifies_write_commands() {
        assert_eq!(timeout_for(&["agent", "start"]), WRITE_TIMEOUT);
        assert_eq!(timeout_for(&["agent", "prompt"]), WRITE_TIMEOUT);
        assert_eq!(timeout_for(&["workspace", "create"]), WRITE_TIMEOUT);
        assert_eq!(timeout_for(&["tab", "create"]), WRITE_TIMEOUT);
        assert_eq!(timeout_for(&["agent", "list"]), READ_TIMEOUT);
        assert_eq!(timeout_for(&["workspace", "list"]), READ_TIMEOUT);
        assert_eq!(timeout_for(&["--version"]), READ_TIMEOUT);
    }
}
