use serde::de::DeserializeOwned;
use serde_json::Value;
use std::path::Path;
use std::process::Command;

use super::dto::{Agent, AgentList, AgentResult, TabCreated, WorkspaceCreated, WorkspaceList};
use crate::config;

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
        let output = Command::new(&self.bin)
            .arg("--version")
            .output()
            .map_err(HerdrError::Spawn)?;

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

    fn run_ok(&self, args: &[&str]) -> Result<(), HerdrError> {
        let output = Command::new(&self.bin)
            .args(args)
            .output()
            .map_err(HerdrError::Spawn)?;

        if !output.status.success() {
            return Err(HerdrError::Command {
                command: format!("{} {}", self.bin, args.join(" ")),
                status: output.status.to_string(),
                message: error_message(&output.stdout, &output.stderr),
            });
        }

        Ok(())
    }

    fn run_json<T: DeserializeOwned>(&self, args: &[&str]) -> Result<T, HerdrError> {
        let output = Command::new(&self.bin)
            .args(args)
            .output()
            .map_err(HerdrError::Spawn)?;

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
}
