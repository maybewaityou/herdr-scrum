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
    /// Headless assistant used by the TUI sprint planner.
    pub sprint_planner: SprintPlannerConfig,
}

/// Which installed requirements-workflow skill set the planner should adopt.
///
/// `Auto` detects both supported sets and prefers Matt Pocock's skills when
/// they are installed alongside Superpowers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SkillsMode {
    #[default]
    Auto,
    Off,
    #[serde(
        rename = "mattpocock",
        alias = "matt-pocock",
        alias = "mattpocock-skills"
    )]
    MattPocock,
    Superpowers,
}

/// Headless command that turns a requirements conversation into a sprint plan.
///
/// The default targets `pi` in print mode. `{session}`, `{system}` and `{cwd}`
/// are expanded in `args`; the user's message is always appended as the last
/// argument, and stdout is treated as the assistant's reply.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct SprintPlannerConfig {
    pub command: String,
    pub args: Vec<String>,
    pub timeout_secs: u64,
    /// Adopt `mattpocock/skills` or `superpowers` when installed.
    pub skills: SkillsMode,
}

impl Default for SprintPlannerConfig {
    fn default() -> Self {
        Self {
            command: "pi".to_string(),
            args: vec![
                "-p".to_string(),
                "--no-tools".to_string(),
                "--no-context-files".to_string(),
                "--no-extensions".to_string(),
                "--no-skills".to_string(),
                "--no-prompt-templates".to_string(),
                "--no-mcp".to_string(),
                "--no-approve".to_string(),
                "--session-id".to_string(),
                "{session}".to_string(),
                "--system-prompt".to_string(),
                "{system}".to_string(),
            ],
            timeout_secs: 180,
            skills: SkillsMode::Auto,
        }
    }
}

impl SprintPlannerConfig {
    /// Expand placeholders so the command can point at any headless agent.
    pub fn expand_args(&self, session: &str, system: &str, cwd: &std::path::Path) -> Vec<String> {
        let cwd = cwd.display().to_string();
        self.args
            .iter()
            .map(|arg| {
                arg.replace("{session}", session)
                    .replace("{system}", system)
                    .replace("{cwd}", &cwd)
            })
            .collect()
    }

    pub fn timeout(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.timeout_secs.clamp(1, 3600))
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sprint_planner_defaults_to_pi_headless() {
        let planner = SprintPlannerConfig::default();
        assert_eq!(planner.command, "pi");
        assert!(planner.args.iter().any(|arg| arg == "-p"));
        assert!(planner.args.iter().any(|arg| arg == "{session}"));
        assert!(planner.args.iter().any(|arg| arg == "{system}"));
    }

    #[test]
    fn sprint_planner_can_be_overridden() {
        let config: Config = toml::from_str(
            r#"
            [sprint_planner]
            command = "my-agent"
            args = ["--print", "--session", "{session}"]
            timeout_secs = 30
            "#,
        )
        .expect("config");

        assert_eq!(config.sprint_planner.command, "my-agent");
        assert_eq!(
            config.sprint_planner.args,
            vec!["--print", "--session", "{session}"]
        );
        assert_eq!(config.sprint_planner.timeout().as_secs(), 30);
    }

    #[test]
    fn sprint_planner_keeps_default_args_when_only_the_command_is_set() {
        let config: Config = toml::from_str(
            r#"
            [sprint_planner]
            command = "claude"
            "#,
        )
        .expect("config");

        assert_eq!(config.sprint_planner.command, "claude");
        assert_eq!(
            config.sprint_planner.args,
            SprintPlannerConfig::default().args
        );
    }

    #[test]
    fn sprint_planner_skills_mode_defaults_to_auto_and_parses_aliases() {
        assert_eq!(SprintPlannerConfig::default().skills, SkillsMode::Auto);

        let cases = [
            ("auto", SkillsMode::Auto),
            ("off", SkillsMode::Off),
            ("mattpocock", SkillsMode::MattPocock),
            ("matt-pocock", SkillsMode::MattPocock),
            ("superpowers", SkillsMode::Superpowers),
        ];
        for (value, expected) in cases {
            let config: Config =
                toml::from_str(&format!("[sprint_planner]\nskills = \"{value}\"\n"))
                    .expect("config");
            assert_eq!(config.sprint_planner.skills, expected, "value: {value}");
        }
    }

    #[test]
    fn expands_planner_placeholders() {
        let planner = SprintPlannerConfig {
            args: vec![
                "{session}".to_string(),
                "{system}".to_string(),
                "{cwd}".to_string(),
            ],
            ..SprintPlannerConfig::default()
        };

        let args = planner.expand_args("s1", "be helpful", std::path::Path::new("/tmp/repo"));
        assert_eq!(args, vec!["s1", "be helpful", "/tmp/repo"]);
    }
}
