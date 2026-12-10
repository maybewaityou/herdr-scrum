use serde::Deserialize;
use std::collections::HashMap;
use std::path::PathBuf;

pub const PLUGIN_ID: &str = "maybewaityou.scrum";

/// How `item start` arranges Herdr workspaces.
///
/// `Shared` keeps one workspace per board and opens one tab per item.
/// `PerItem` creates a dedicated workspace for every started item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WorkspaceMode {
    #[default]
    Shared,
    PerItem,
}

impl WorkspaceMode {
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "per-item" | "per_item" | "peritem" | "per_item_workspace" => Self::PerItem,
            _ => Self::Shared,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Shared => "shared",
            Self::PerItem => "per-item",
        }
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct Config {
    pub default_board: Option<String>,
    pub default_sprint_days: Option<u32>,
    pub default_agent_kind: Option<String>,
    /// `"shared"` (default) or `"per-item"`.
    pub workspace_mode: Option<String>,
    /// Native arguments passed to the agent binary, keyed by Herdr agent kind.
    ///
    /// ```toml
    /// [agent_args]
    /// claude = ["--dangerously-skip-permissions"]
    /// ```
    pub agent_args: HashMap<String, Vec<String>>,
}

impl Config {
    pub fn load() -> Self {
        let path = plugin_config_dir().join("config.toml");
        std::fs::read_to_string(path)
            .ok()
            .and_then(|raw| toml::from_str(&raw).ok())
            .unwrap_or_default()
    }

    pub fn sprint_days(&self) -> u32 {
        self.default_sprint_days.unwrap_or(14).clamp(1, 90)
    }

    pub fn agent_args_for(&self, kind: &str) -> Vec<String> {
        self.agent_args.get(kind).cloned().unwrap_or_default()
    }

    pub fn workspace_mode(&self) -> WorkspaceMode {
        self.workspace_mode
            .as_deref()
            .map(WorkspaceMode::parse)
            .unwrap_or_default()
    }
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn env_path(key: &str) -> Option<PathBuf> {
    std::env::var_os(key).map(PathBuf::from)
}

/// The Herdr binary used for all CLI calls. Herdr injects this for plugins.
pub fn herdr_bin_path() -> String {
    std::env::var("HERDR_BIN_PATH").unwrap_or_else(|_| "herdr".to_string())
}

pub fn socket_path() -> PathBuf {
    env_path("HERDR_SOCKET_PATH").unwrap_or_else(|| home_dir().join(".config/herdr/herdr.sock"))
}

pub fn plugin_config_dir() -> PathBuf {
    env_path("HERDR_PLUGIN_CONFIG_DIR").unwrap_or_else(|| {
        home_dir()
            .join(".config/herdr/plugins/config")
            .join(PLUGIN_ID)
    })
}

pub fn plugin_state_dir() -> PathBuf {
    env_path("HERDR_PLUGIN_STATE_DIR").unwrap_or_else(|| {
        home_dir()
            .join(".local/state/herdr/plugins")
            .join(PLUGIN_ID)
    })
}

pub fn db_path() -> PathBuf {
    plugin_state_dir().join("scrum.db")
}

pub fn context_json() -> Option<String> {
    std::env::var("HERDR_PLUGIN_CONTEXT_JSON").ok()
}
