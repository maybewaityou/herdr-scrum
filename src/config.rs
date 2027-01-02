//! The settings in `config.toml`, with their defaults and what single boards override, and the
//! directories and files that herdr-scrum uses.

use jiff::SignedDuration;
use serde::de::Error;
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use toml::de::{DeTable, DeValue};

use crate::domain::{
    Board, Difficulty, Item, MachineColor, Message, guard_own_alias, machine_alias,
};

pub const PLUGIN_ID: &str = "maybewaityou.scrum";

/// Minimum Herdr version this plugin supports; must match `herdr-plugin.toml`.
pub const MIN_HERDR_VERSION: &str = "0.9.5";

/// The oldest Git that everything works with, as `docs/machines.md` says.
pub const MIN_GIT_VERSION: &str = "2.30.0";

/// The oldest Git that can make a merge again without a checkout, which finds Extra Changes.
pub const REDO_GIT_VERSION: &str = "2.38.0";

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("read {path}: {source}")]
    Read {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("parse {path}: {}{source}", line_of_its_own(.unknown.as_ref()))]
    Parse {
        path: String,
        /// Where in the file the mistake is, counted from 1, if that is known.
        line: Option<usize>,
        /// What to say if the mistake is a name that is no setting where it is. The board, the
        /// warning of a command and `doctor` all say it in these words.
        unknown: Option<Message>,
        #[source]
        source: Box<toml::de::Error>,
    },
    #[error("start prompt template: {0}")]
    StartTemplate(String),
    #[error("read start prompt template {path}: {source}")]
    StartTemplateRead {
        path: String,
        #[source]
        source: std::io::Error,
    },
}

impl ConfigError {
    /// In which line of the file the mistake is, if that is known.
    pub fn line(&self) -> Option<usize> {
        match self {
            Self::Parse { line, .. } => *line,
            _ => None,
        }
    }

    /// What is wrong, without the path and the line.
    pub fn reason(&self) -> String {
        match self {
            Self::Parse {
                unknown: Some(unknown),
                ..
            } => unknown.to_string(),
            Self::Parse { source, .. } => source.message().trim_end().to_string(),
            Self::Read { source, .. } | Self::StartTemplateRead { source, .. } => {
                source.to_string()
            }
            Self::StartTemplate(reason) => reason.clone(),
        }
    }
}

fn line_of_its_own(message: Option<&Message>) -> String {
    message.map_or_else(String::new, |message| format!("{message}\n"))
}

/// Where in the file `raw` the mistake is that `error` is about, and what to say if it is a
/// name that is no setting there.
fn mistake(raw: &str, error: &toml::de::Error) -> (Option<Range<usize>>, Option<Message>) {
    let span = error.span();
    let file = span.as_ref().and_then(|_| DeTable::parse(raw).ok());
    let field = unknown_field(error);
    // A list or a string where a kind has its section is a type mistake, not a name that is no
    // setting there.
    if field.is_none()
        && let (Some(file), Some(span)) = (file.as_ref(), span.as_ref())
        && let Some(message) = extra_agent_args_without_a_section(raw, file.get_ref(), span)
    {
        return (Some(span.clone()), Some(message));
    }
    let place = file.as_ref().zip(span.as_ref()).and_then(|(file, span)| {
        let file = file.get_ref();
        let limit = misnamed_limit(file, span).and_then(|name| entry_at(raw, file, &name));
        limit.or_else(|| entry_at(raw, file, span))
    });
    let unknown = unknown_setting(raw, field, place.clone());
    let named = place.filter(|_| unknown.is_some()).map(|(_, key)| key);
    (named.or(span), unknown)
}

/// The first name in `[wip_limits.machines]` that no Machine can have, if `span` is that whole
/// section: [`by_machine`] cannot say where in it the name is.
fn misnamed_limit(file: &DeTable<'_>, span: &Range<usize>) -> Option<Range<usize>> {
    let limits = file.get("wip_limits")?.get_ref().as_table()?;
    let (section, machines) = limits.get_key_value("machines")?;
    if ![section.span(), machines.span()].contains(span) {
        return None;
    }
    let mut names = machines.get_ref().as_table()?.keys();
    let wrong = names.find(|name| crate::domain::machine_name(name.get_ref()).is_err())?;
    Some(wrong.span())
}

/// What to say if the name of `entry` is no setting where it is: in which section that is, and
/// where the setting belongs if there is one with this name. `unknown` is the name if serde has
/// rejected it.
fn unknown_setting(
    raw: &str,
    unknown: Option<&str>,
    entry: Option<(Vec<&str>, Range<usize>)>,
) -> Option<Message> {
    let Some((sections, key)) = entry.filter(|(sections, _)| !sections.is_empty()) else {
        return unknown.map(|name| Message::new("there is no setting `{}`", [name.to_string()]));
    };
    // The human chooses the names in these sections, so only the value of a setting that does
    // not belong there is wrong.
    let takes_any_name = matches!(
        sections[..],
        ["agent_args" | "boards" | "extra_agent_args" | "keys" | "machines"]
            | ["wip_limits", "machines"]
    );
    let is_misplaced = (unknown.is_some() || takes_any_name) && is_misplaced(raw, &key);
    (unknown.is_some() || is_misplaced)
        .then(|| no_setting(&sections.join("."), &raw[key.clone()], is_misplaced))
}

/// That `section` has no setting `name`, and where to move it if it `is_misplaced` there.
fn no_setting(section: &str, name: &str, is_misplaced: bool) -> Message {
    let template = if is_misplaced {
        "`[{}]` has no setting `{}`; move it above the first `[...]`"
    } else {
        "`[{}]` has no setting `{}`"
    };
    Message::new(template, [section.to_string(), name.to_string()])
}

/// A kind of agent written as a list or a string right under `[extra_agent_args]`, as
/// `[agent_args]` takes it, instead of in a section of its own: what to say instead. `span` is
/// where the mistake is.
fn extra_agent_args_without_a_section(
    raw: &str,
    file: &DeTable<'_>,
    span: &Range<usize>,
) -> Option<Message> {
    let extra = file.get("extra_agent_args")?.get_ref().as_table()?;
    extra.iter().find_map(|(key, value)| {
        let value_span = value.span();
        let at_value = value_span.start <= span.start && span.end <= value_span.end;
        let is_list_or_string = matches!(value.get_ref(), DeValue::Array(_) | DeValue::String(_));
        // A setting of the whole file that ended up here is told where to move, not how to write
        // its kind.
        if !(at_value && is_list_or_string) || is_misplaced(raw, &key.span()) {
            return None;
        }
        let kind = raw.get(key.span())?;
        Some(Message::new(
            "`[extra_agent_args]` has no setting `{}`; write a section `[extra_agent_args.{}]` with \
             `easy`, `medium`, `hard`, `review` or `finalize`",
            [kind.to_string(), kind.to_string()],
        ))
    })
}

/// The names in `[keys]` that could be a setting of the whole file in the wrong place.
fn misplaced_keys(raw: &str) -> HashSet<String> {
    let Ok(file) = DeTable::parse(raw) else {
        return HashSet::new();
    };
    let keys = file.get_ref().get("keys");
    let keys = keys.and_then(|keys| keys.get_ref().as_table());
    let names = keys.into_iter().flat_map(|keys| keys.keys());
    names
        .filter(|name| is_misplaced(raw, &name.span()))
        .map(|name| name.get_ref().to_string())
        .collect()
}

/// The name that `deny_unknown_fields` has rejected, from what serde says about it.
fn unknown_field(error: &toml::de::Error) -> Option<&str> {
    let (name, _) = error
        .message()
        .strip_prefix("unknown field `")?
        .split_once('`')?;
    Some(name)
}

/// The entry of `table` whose key or value is at `span`: the names of the sections that it is
/// in, as they are in the file, and where its key is.
fn entry_at<'a>(
    raw: &'a str,
    table: &DeTable<'_>,
    span: &Range<usize>,
) -> Option<(Vec<&'a str>, Range<usize>)> {
    table.iter().find_map(|(key, value)| {
        if key.span() == *span || value.span() == *span {
            return Some((Vec::new(), key.span()));
        }
        let (mut sections, found) = match value.get_ref() {
            DeValue::Table(table) => entry_at(raw, table, span),
            DeValue::Array(values) => values
                .iter()
                .find_map(|value| entry_at(raw, value.get_ref().as_table()?, span)),
            _ => None,
        }?;
        sections.insert(0, raw.get(key.span())?);
        Some((sections, found))
    })
}

/// Whether the setting whose name is at `key`, inside a section, would be one of the whole file
/// above the first `[...]`.
fn is_misplaced(raw: &str, key: &Range<usize>) -> bool {
    let is_header = |line: &str| line.trim_start().starts_with('[');
    let before = &raw[..key.start];
    let (above, own_line) = before.rsplit_once('\n').unwrap_or(("", before));
    if is_header(own_line) || !above.lines().any(is_header) {
        return false;
    }
    let alone = toml::from_str::<Config>(&format!("{} = 0", &raw[key.clone()]));
    alone.map_or_else(|error| unknown_field(&error).is_none(), |_| true)
}

/// How `item start` arranges Herdr workspaces.
///
/// `Shared` keeps one workspace per board and opens one tab per item.
/// `PerItem` creates a dedicated workspace for every started item.
/// `Worktree` creates (or reuses) a Git worktree per item, opens it as a
/// dedicated workspace, and runs the agent inside that checkout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WorkspaceMode {
    #[default]
    Shared,
    PerItem,
    Worktree,
}

impl WorkspaceMode {
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "per-item" | "per_item" | "peritem" | "per_item_workspace" => Self::PerItem,
            "worktree" | "work-tree" | "git-worktree" | "git_worktree" => Self::Worktree,
            _ => Self::Shared,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Shared => "shared",
            Self::PerItem => "per-item",
            Self::Worktree => "worktree",
        }
    }

    /// How `item` is worked on if its board has this mode: one that is marked always has a
    /// worktree of its own.
    pub fn for_item(self, item: &Item) -> Self {
        if item.always_worktree {
            Self::Worktree
        } else {
            self
        }
    }

    /// True when every item gets its own workspace, so per-item badges can be
    /// published on that workspace instead of a board-level summary.
    pub fn is_dedicated(self) -> bool {
        matches!(self, Self::PerItem | Self::Worktree)
    }
}

/// Language used for agent-facing briefs and for the agent's replies.
///
/// `en` (default) and `zh` have built-in briefs. Any other non-empty value is
/// treated as a free-form language name: the brief stays English but carries
/// an explicit instruction to answer in that language. This is independent of
/// `[ui] locale`, which only localizes the TUI chrome.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum AgentLanguage {
    #[default]
    English,
    Chinese,
    Other(String),
}

impl AgentLanguage {
    /// Parse `agent_language`. Unset or blank means English.
    pub fn parse(value: Option<&str>) -> Self {
        let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
            return Self::English;
        };
        match value.to_ascii_lowercase().as_str() {
            "en" | "eng" | "english" | "en-us" | "en_us" | "en-gb" | "en_gb" => Self::English,
            "zh" | "zh-cn" | "zh_cn" | "zh-hans" | "zh_hans" | "chinese" | "中文" | "简体中文" => {
                Self::Chinese
            }
            _ => Self::Other(value.to_string()),
        }
    }

    pub fn is_chinese(&self) -> bool {
        matches!(self, Self::Chinese)
    }

    /// Short human-readable label (`en`, `zh`, or the configured name).
    pub fn label(&self) -> &str {
        match self {
            Self::English => "en",
            Self::Chinese => "zh",
            Self::Other(name) => name,
        }
    }

    /// Instruction appended to a brief so the agent narrates and answers in the
    /// configured language. `None` for English, the built-in brief language.
    pub fn reply_directive(&self) -> Option<String> {
        match self {
            Self::English => None,
            Self::Chinese => Some(
                "请使用简体中文进行所有过程说明、备注（--note）和最终总结；命令、代码、标识符与命令输出保持原样。"
                    .to_string(),
            ),
            Self::Other(name) => Some(format!(
                "Use {name} for all explanations, notes (--note), and the final summary. \
                 Keep commands, code, identifiers, and command output unchanged."
            )),
        }
    }
}

/// The entries of `[keys]`. A string value can bind an action; any other value has no effect,
/// as a key is a single character, and does not make the whole file invalid.
#[derive(Debug, Clone, Default)]
pub struct KeysConfig {
    /// The entries whose value is a string.
    pub strings: HashMap<String, String>,
    /// The entries whose value is not a string, with the value as TOML writes it, for the
    /// warning.
    pub not_strings: BTreeMap<String, String>,
}

impl std::ops::Deref for KeysConfig {
    type Target = HashMap<String, String>;

    fn deref(&self) -> &Self::Target {
        &self.strings
    }
}

impl From<HashMap<String, String>> for KeysConfig {
    fn from(strings: HashMap<String, String>) -> Self {
        Self {
            strings,
            not_strings: BTreeMap::new(),
        }
    }
}

impl<'de> Deserialize<'de> for KeysConfig {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let entries = HashMap::<String, toml::Value>::deserialize(deserializer)?;
        let mut keys = Self::default();
        for (name, value) in entries {
            match value {
                toml::Value::String(text) => {
                    keys.strings.insert(name, text);
                }
                other => {
                    keys.not_strings.insert(name, other.to_string());
                }
            }
        }
        Ok(keys)
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub default_board: Option<String>,
    pub default_sprint_days: Option<u32>,
    pub default_agent_kind: Option<String>,
    /// Language used for agent briefs and replies: `en` (default), `zh`, or
    /// any free-form language name. Independent of `[ui] locale`.
    pub agent_language: Option<String>,
    /// `"shared"` (default), `"per-item"` or `"worktree"`. Read it through
    /// [`Config::workspace_mode_for`], which applies the board's override.
    pub workspace_mode: Option<String>,
    /// Native arguments passed to the agent binary, keyed by Herdr agent kind. Read them through
    /// [`Config::agent_args_for`], which adds the ones of `extra_agent_args`.
    ///
    /// ```toml
    /// [agent_args]
    /// claude = ["--dangerously-skip-permissions"]
    /// ```
    pub agent_args: HashMap<String, Vec<String>>,
    /// More of them, by what the agent is for.
    ///
    /// ```toml
    /// [extra_agent_args.claude]
    /// easy = ["--effort", "medium"]
    /// review = ["--effort", "high"]
    /// ```
    pub extra_agent_args: HashMap<String, ExtraAgentArgs>,
    /// Headless assistant used by the TUI sprint planner.
    pub sprint_planner: SprintPlannerConfig,
    /// Best-effort desktop notifications when an item needs the human.
    pub notifications: NotificationsConfig,
    /// Task brief template used by `item start`.
    pub start: StartConfig,
    /// The branch an item's work starts from and is merged back into, and the
    /// setup of its worktree. Read it through [`Config::base_branch_for`] and
    /// [`Config::setup_for`].
    pub worktree: WorktreeConfig,
    /// Agent review policy for items in Review. Read it through
    /// [`Config::review_for`].
    pub review: ReviewConfig,
    /// Merge and cleanup policy applied when an item moves Review -> Done.
    /// Read it through [`Config::finalize_for`].
    pub finalize: FinalizeConfig,
    /// How long the board waits for commands that agents run in the background with `item test`,
    /// `item review test` and `item finalize test`. Read it through
    /// [`Config::agent_test_limit`].
    pub agent_tests: AgentTestsConfig,
    /// Soft WIP limits shown as warnings; they never block a move. Only the Start Queue
    /// keeps to the one for In Progress.
    pub wip_limits: WipLimitsConfig,
    /// What the human wants of each Machine as long as this computer is the Main Machine, by
    /// its name at the Hub. Read it through [`Config::machine`].
    ///
    /// ```toml
    /// [machines.studio]
    /// priority = 1
    ///
    /// [machines.air]
    /// max_difficulty = "medium"
    ///
    /// [machines.vps]
    /// assign = false
    ///
    /// [machines.macbook-pro]
    /// may_change = true
    /// ```
    #[serde(deserialize_with = "machine_settings")]
    pub machines: BTreeMap<String, MachineConfig>,
    /// TUI behaviour: polling interval and mouse capture.
    pub ui: UiConfig,
    /// Automatic full-board backups.
    pub backup: BackupConfig,
    /// TUI single-character key bindings, keyed by action name. Any name is accepted, because
    /// an error would make the whole file invalid; the board and `doctor` warn of the others.
    pub keys: KeysConfig,
    /// See [`misplaced_keys`]. Some are actions, because `start` and `review` are sections too.
    #[serde(skip)]
    pub misplaced_keys: HashSet<String>,
    /// Whether `config.toml` could not be read when this config was made. The other settings
    /// hold the built-in defaults or the previous config, but the steps that act by them wait
    /// until the file is readable again: the Hub step dispatches nothing, reports no Base Branch
    /// and keeps the aliases, colours and queue that the copies have; sync starts and merges
    /// nothing. Messages, arrived reports and staying online go on.
    #[serde(skip)]
    pub settings_unreadable: bool,
    /// Definition of Done applied to every board unless overridden.
    pub dod: DodConfig,
    /// Definition of Ready applied to every board unless overridden.
    pub dor: DorConfig,
    /// Sprint Review / Increment options.
    pub sprint_review: SprintReviewConfig,
    /// Sprint timebox behaviour.
    pub sprint: SprintConfig,
    /// The Facilitator run by `sync --watch`: escalations, the daily standup
    /// digest and Sprint event reminders. Off by default.
    pub facilitator: FacilitatorConfig,
    /// Per-board overrides keyed by board slug.
    ///
    /// ```toml
    /// [boards.my-repo.dod]
    /// items = [{ text = "Docs updated" }]
    ///
    /// [boards.my-repo.worktree]
    /// base_branch = "develop"
    /// ```
    pub boards: HashMap<String, BoardOverrides>,
}

/// The Definition of Done: entries briefed to agents and checked before Done.
///
/// `enforce` decides what the Review -> Done gate does when an entry with a
/// `check` command fails: `off` never runs checks, `warn` (default) reports
/// failures but moves the item, and `block` rejects the move unless it is
/// forced (the bypass is recorded as an event).
#[derive(Debug, Clone, Deserialize, Default, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct DodConfig {
    pub items: Vec<crate::domain::DodItem>,
    pub enforce: crate::domain::Enforce,
    /// Per-check timeout in seconds (default 600).
    pub timeout_secs: Option<u64>,
    /// See [`Config::max_running_checks`]. It only counts in the global section.
    pub max_running: Option<u32>,
}

impl DodConfig {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Whether the Done gate has anything to run.
    pub fn gate_active(&self) -> bool {
        self.enforce != crate::domain::Enforce::Off
            && self.items.iter().any(|item| item.check().is_some())
    }

    pub fn timeout(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.timeout_secs.unwrap_or(600).clamp(1, 7200))
    }

    /// Configuration problems that do not make the TOML invalid.
    pub fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        for (index, item) in self.items.iter().enumerate() {
            if item.text.trim().is_empty() {
                problems.push(format!("item {} has empty text", index + 1));
            }
            if item.check.is_some() && item.check().is_none() {
                problems.push(format!("item {:?} has an empty check", item.text));
            }
            if self.items[..index]
                .iter()
                .any(|other| crate::domain::same_text(&other.text, &item.text))
            {
                problems.push(format!("item {:?} is listed twice", item.text));
            }
        }
        if self.enforce == crate::domain::Enforce::Block
            && !self.items.iter().any(|item| item.check().is_some())
        {
            problems.push(
                "enforce = \"block\" has no effect without at least one item with a check"
                    .to_string(),
            );
        }
        problems
    }
}

/// Sprint timebox options.
///
/// An active sprint past its end date is reported by the TUI and `sync`;
/// `auto_close = true` closes it there instead (the goal outcome stays
/// unrecorded and can be read from the review).
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct SprintConfig {
    pub auto_close: bool,
    /// Closed sprints averaged for the capacity suggestion (default 3).
    pub forecast_sprints: Option<usize>,
}

impl SprintConfig {
    pub fn forecast_sprints(&self) -> usize {
        self.forecast_sprints.unwrap_or(3).clamp(1, 20)
    }
}

/// Sprint Review options.
///
/// `tag = true` tags the base branch (`[worktree] base_branch`, else the
/// repository's current branch) as `<tag_prefix><sprint>` when a sprint
/// closes, anchoring the Increment.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct SprintReviewConfig {
    pub tag: bool,
    /// Default `sprint/`.
    pub tag_prefix: Option<String>,
}

impl SprintReviewConfig {
    pub fn tag_prefix(&self) -> &str {
        self.tag_prefix
            .as_deref()
            .map(str::trim)
            .filter(|prefix| !prefix.is_empty())
            .unwrap_or("sprint/")
    }
}

/// Settings that one board may override.
///
/// `dod` and `dor` replace the global section as a whole. `worktree`,
/// `review`, `finalize` and `facilitator` are merged field by field, so an
/// override only needs the fields that differ.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct BoardOverrides {
    pub workspace_mode: Option<String>,
    pub worktree: WorktreeConfig,
    pub review: ReviewConfig,
    pub finalize: FinalizeConfig,
    pub dod: Option<DodConfig>,
    pub dor: Option<DorConfig>,
    /// Merged field by field over the global `[facilitator]`.
    pub facilitator: Option<FacilitatorConfig>,
}

impl BoardOverrides {
    /// `self` with every field that it leaves unset taken from `base`, the section of the
    /// board's other name. A field that both set is the one of `self`. `dod` and `dor` replace
    /// the section as a whole, so `self` takes them whole.
    pub fn over(&self, base: &BoardOverrides) -> BoardOverrides {
        // The board's name wins as a whole, also between `[worktree] base_branch` and its
        // former name in `[finalize]`.
        let base_branch = match (&self.worktree.base_branch, &self.finalize.base_branch) {
            (Some(_), _) => (
                self.worktree.base_branch.clone(),
                self.finalize.base_branch.clone(),
            ),
            (None, Some(_)) => (None, self.finalize.base_branch.clone()),
            (None, None) => (
                base.worktree.base_branch.clone(),
                base.finalize.base_branch.clone(),
            ),
        };
        BoardOverrides {
            workspace_mode: self
                .workspace_mode
                .clone()
                .or_else(|| base.workspace_mode.clone()),
            worktree: WorktreeConfig {
                base_branch: base_branch.0,
                setup: self
                    .worktree
                    .setup
                    .clone()
                    .or_else(|| base.worktree.setup.clone()),
                setup_timeout_secs: self
                    .worktree
                    .setup_timeout_secs
                    .or(base.worktree.setup_timeout_secs),
            },
            review: ReviewConfig {
                agent: self
                    .review
                    .agent
                    .clone()
                    .or_else(|| base.review.agent.clone()),
                fallback_agent: self
                    .review
                    .fallback_agent
                    .clone()
                    .or_else(|| base.review.fallback_agent.clone()),
                auto: self.review.auto.or(base.review.auto),
                max_rework: self.review.max_rework.or(base.review.max_rework),
                auto_done: self.review.auto_done.or(base.review.auto_done),
            },
            finalize: FinalizeConfig {
                agent: self
                    .finalize
                    .agent
                    .clone()
                    .or_else(|| base.finalize.agent.clone()),
                base_branch: base_branch.1,
                merge_args: self
                    .finalize
                    .merge_args
                    .clone()
                    .or_else(|| base.finalize.merge_args.clone()),
                prepare_ahead: self.finalize.prepare_ahead.or(base.finalize.prepare_ahead),
            },
            dod: self.dod.clone().or_else(|| base.dod.clone()),
            dor: self.dor.clone().or_else(|| base.dor.clone()),
            facilitator: match (&self.facilitator, &base.facilitator) {
                (Some(own), Some(other)) => Some(own.over(other)),
                (Some(own), None) => Some(own.clone()),
                (None, Some(other)) => Some(other.clone()),
                (None, None) => None,
            },
        }
    }
}

/// The Facilitator (see `GLOSSARY.md` and ADR 0001): a rule-based step of
/// every sync that escalates long Impediments and Waiting for Approval, sends a
/// daily standup digest and reminds about Sprint events. It only notifies,
/// whether or not `[notifications] enabled` is set, and records its own events;
/// it never changes the board.
///
/// Every field is optional so `[boards.<slug>.facilitator]` can override
/// single settings; [`Config::facilitator_for`] resolves the defaults.
#[derive(Debug, Clone, Deserialize, Default, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct FacilitatorConfig {
    /// Default `false`.
    pub enabled: Option<bool>,
    /// Local time of the daily standup digest, `HH:MM` (default `09:00`);
    /// `"off"` disables the digest.
    pub standup_at: Option<String>,
    /// Escalate Waiting for Approval after this many minutes (default 10).
    pub approval_after_mins: Option<u64>,
    /// Escalate an Impediment after this many hours (default 4).
    pub impediment_after_hours: Option<u64>,
    /// Remind once when an item stays In Progress or in Review for this many hours
    /// (default 48); `0` disables the reminder.
    pub aging_after_hours: Option<u64>,
    /// Remind once a day when fewer Ready items can start than this while the Backlog
    /// has items (default 3); `0` disables the reminder.
    pub refine_below: Option<usize>,
}

const DEFAULT_STANDUP_AT: jiff::civil::Time = jiff::civil::time(9, 0, 0, 0);
const DEFAULT_APPROVAL_AFTER_MINS: u64 = 10;
const DEFAULT_IMPEDIMENT_AFTER_HOURS: u64 = 4;
const DEFAULT_AGING_AFTER_HOURS: u64 = 48;
const DEFAULT_REFINE_BELOW: usize = 3;

impl FacilitatorConfig {
    /// `self` with every unset field taken from `base`.
    fn over(&self, base: &FacilitatorConfig) -> FacilitatorConfig {
        FacilitatorConfig {
            enabled: self.enabled.or(base.enabled),
            standup_at: self.standup_at.clone().or_else(|| base.standup_at.clone()),
            approval_after_mins: self.approval_after_mins.or(base.approval_after_mins),
            impediment_after_hours: self.impediment_after_hours.or(base.impediment_after_hours),
            aging_after_hours: self.aging_after_hours.or(base.aging_after_hours),
            refine_below: self.refine_below.or(base.refine_below),
        }
    }

    /// `Ok(None)` for `"off"`; `Err` for a value that is not `HH:MM`.
    fn parse_standup_at(&self) -> Result<Option<jiff::civil::Time>, String> {
        let Some(raw) = self.standup_at.as_deref().map(str::trim) else {
            return Ok(Some(DEFAULT_STANDUP_AT));
        };
        if raw.eq_ignore_ascii_case("off") {
            return Ok(None);
        }
        let parsed = raw
            .split_once(':')
            .and_then(|(hour, minute)| Some((hour.parse::<i8>().ok()?, minute.parse::<i8>().ok()?)))
            .filter(|(hour, minute)| {
                (0..24).contains(hour) && (0..60).contains(minute) && raw.len() <= 5
            });
        match parsed {
            Some((hour, minute)) => Ok(Some(jiff::civil::time(hour, minute, 0, 0))),
            None => Err(format!("standup_at {raw:?} is not HH:MM or \"off\"")),
        }
    }

    /// Configuration problems that do not make the TOML invalid. Bad values
    /// fall back to their defaults.
    pub fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if let Err(problem) = self.parse_standup_at() {
            problems.push(problem);
        }
        if self.approval_after_mins == Some(0) {
            problems.push("approval_after_mins must be at least 1".to_string());
        }
        if self.impediment_after_hours == Some(0) {
            problems.push("impediment_after_hours must be at least 1".to_string());
        }
        problems
    }

    fn resolve(&self) -> FacilitatorSettings {
        FacilitatorSettings {
            enabled: self.enabled.unwrap_or(false),
            standup_at: self.parse_standup_at().unwrap_or(Some(DEFAULT_STANDUP_AT)),
            approval_after: jiff::SignedDuration::from_mins(
                self.approval_after_mins
                    .filter(|mins| *mins > 0)
                    .unwrap_or(DEFAULT_APPROVAL_AFTER_MINS)
                    .min(7 * 24 * 60) as i64,
            ),
            impediment_after: jiff::SignedDuration::from_hours(
                self.impediment_after_hours
                    .filter(|hours| *hours > 0)
                    .unwrap_or(DEFAULT_IMPEDIMENT_AFTER_HOURS)
                    .min(30 * 24) as i64,
            ),
            aging_after: match self.aging_after_hours {
                Some(0) => None,
                Some(hours) => Some(jiff::SignedDuration::from_hours(hours.min(30 * 24) as i64)),
                None => Some(jiff::SignedDuration::from_hours(
                    DEFAULT_AGING_AFTER_HOURS as i64,
                )),
            },
            refine_below: self.refine_below.unwrap_or(DEFAULT_REFINE_BELOW),
        }
    }
}

/// The Facilitator settings in effect for one board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FacilitatorSettings {
    pub enabled: bool,
    /// Local time of the daily standup digest; `None` when disabled.
    pub standup_at: Option<jiff::civil::Time>,
    pub approval_after: jiff::SignedDuration,
    pub impediment_after: jiff::SignedDuration,
    /// How long an item may stay In Progress or in Review before the human is reminded
    /// once; `None` when disabled (0 hours).
    pub aging_after: Option<jiff::SignedDuration>,
    /// How few Ready items can start before the human is reminded to refine the Backlog;
    /// `0` when disabled.
    pub refine_below: usize,
}

/// The Definition of Ready: what an item needs before it may enter Ready.
///
/// Every rule is off by default, so an unconfigured board has no DoR. Items
/// that miss a rule carry `⚠ not ready` in the TUI; moving Backlog -> Ready is
/// warned about (`enforce = "warn"`, default) or refused (`"block"`, bypass
/// with `--force`, recorded as `dor_bypassed`).
#[derive(Debug, Clone, Deserialize, Default, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct DorConfig {
    /// Acceptance criteria must be written.
    pub require_acceptance: bool,
    /// A story-point estimate must be set.
    pub require_points: bool,
    /// A description must be written.
    pub require_description: bool,
    /// Every dependency must be Done or Cancelled.
    pub require_dependencies_done: bool,
    /// Items estimated above this should be split first.
    pub max_points: Option<u32>,
    pub enforce: crate::domain::Enforce,
}

impl DorConfig {
    /// Whether any rule is configured.
    pub fn is_active(&self) -> bool {
        self.enforce != crate::domain::Enforce::Off
            && (self.require_acceptance
                || self.require_points
                || self.require_description
                || self.require_dependencies_done
                || self.max_points.is_some())
    }

    /// Unmet rules for `item`; `open_blockers` counts its unfinished
    /// dependencies.
    pub fn problems_for(
        &self,
        item: &crate::domain::Item,
        open_blockers: usize,
    ) -> Vec<crate::domain::Message> {
        use crate::domain::Message;

        if !self.is_active() {
            return Vec::new();
        }
        let blank =
            |value: &Option<String>| value.as_deref().is_none_or(|text| text.trim().is_empty());
        let mut problems = Vec::new();
        if self.require_acceptance && blank(&item.acceptance) {
            problems.push(Message::new("no acceptance criteria", []));
        }
        if self.require_description && blank(&item.description) {
            problems.push(Message::new("no description", []));
        }
        if self.require_points && item.points.is_none() {
            problems.push(Message::new("not estimated", []));
        }
        if let (Some(max), Some(points)) = (self.max_points, item.points)
            && points > max
        {
            problems.push(Message::new(
                "{} points is above {}; split it",
                [points.to_string(), max.to_string()],
            ));
        }
        if self.require_dependencies_done && open_blockers > 0 {
            let template = if open_blockers == 1 {
                "{} open dependency"
            } else {
                "{} open dependencies"
            };
            problems.push(Message::new(template, [open_blockers.to_string()]));
        }
        problems
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct BackupConfig {
    /// Directory for automatic backups; omitted disables them.
    pub dir: Option<String>,
    /// Minimum hours between backups (1..=720, default 24).
    pub interval_hours: Option<u64>,
    /// How many backups to keep (1..=100, default 7).
    pub keep: Option<usize>,
}

impl BackupConfig {
    pub fn interval_hours(&self) -> u64 {
        self.interval_hours.unwrap_or(24).clamp(1, 720)
    }

    pub fn keep(&self) -> usize {
        self.keep.unwrap_or(7).clamp(1, 100)
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct UiConfig {
    /// Board refresh interval in seconds (1..=300, default 10).
    pub refresh_secs: Option<u64>,
    /// Enable mouse capture (default true).
    pub mouse: Option<bool>,
    /// Palette name: `default` (Tokyo Night, dark or light like the terminal),
    /// `dark`, `light` or `mono`.
    pub theme: Option<String>,
    /// TUI language: `en` (default) or `zh`.
    pub locale: Option<String>,
    /// Column order/subset, for example `["backlog", "ready", "in-progress"]`.
    pub columns: Option<Vec<String>>,
    /// Whether the board opens with the Details panel (default false).
    pub details: bool,
    /// Whether cards glide to another column and are highlighted there, and a light moves over
    /// the progress bar while somebody is at work (default true).
    pub animations: Option<bool>,
    /// Shell command that shows an item's changes; read it through
    /// [`UiConfig::diff_command`].
    pub diff_command: Option<String>,
}

/// Works without the item's worktree.
pub const DEFAULT_DIFF_COMMAND: &str = "git diff {base}...{branch}";

impl UiConfig {
    pub fn refresh_interval(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.refresh_secs.unwrap_or(10).clamp(1, 300))
    }

    pub fn mouse_enabled(&self) -> bool {
        self.mouse.unwrap_or(true)
    }

    pub fn animations_enabled(&self) -> bool {
        self.animations.unwrap_or(true)
    }

    /// The theme that counts, by its usual name. An unknown one means `default`.
    pub fn theme(&self) -> &'static str {
        match lowercase(self.theme.as_ref()).as_str() {
            "mono" | "monochrome" => "mono",
            "dark" => "dark",
            "light" => "light",
            _ => "default",
        }
    }

    /// The language that counts, `en` or `zh`. An unknown one means `en`.
    pub fn locale(&self) -> &'static str {
        match lowercase(self.locale.as_ref()).as_str() {
            "zh" | "zh-cn" | "zh_cn" | "chinese" => "zh",
            _ => "en",
        }
    }

    /// What is not as in `opened_with`, by the names in the file, among the settings that
    /// a board only reads when it opens.
    pub fn waiting_since(&self, opened_with: &Self) -> Vec<&'static str> {
        let then = opened_with;
        let settings = [
            ("theme", self.theme() != then.theme()),
            ("locale", self.locale() != then.locale()),
            ("mouse", self.mouse_enabled() != then.mouse_enabled()),
            ("columns", self.columns() != then.columns()),
            ("details", self.details != then.details),
            (
                "refresh_secs",
                self.refresh_interval() != then.refresh_interval(),
            ),
        ];
        let waiting = settings.into_iter().filter(|(_, differs)| *differs);
        waiting.map(|(name, _)| name).collect()
    }

    /// The command behind the board's diff key. `service::diff` expands its
    /// placeholders.
    pub fn diff_command(&self) -> &str {
        match self.diff_command.as_deref().map(str::trim) {
            Some(command) if !command.is_empty() => command,
            _ => DEFAULT_DIFF_COMMAND,
        }
    }

    /// Configured board columns, falling back to the standard six.
    pub fn columns(&self) -> Vec<crate::domain::Status> {
        use std::str::FromStr;

        let Some(values) = &self.columns else {
            return crate::domain::Status::BOARD.to_vec();
        };
        let mut columns = Vec::new();
        for value in values {
            if let Ok(status) = crate::domain::Status::from_str(value)
                && !columns.contains(&status)
            {
                columns.push(status);
            }
        }
        if columns.is_empty() {
            crate::domain::Status::BOARD.to_vec()
        } else {
            columns
        }
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct WipLimitsConfig {
    /// On each Machine, because only what runs on the same computer slows each other down.
    /// Read it through [`Self::in_progress_on`].
    pub in_progress: Option<u32>,
    /// On the whole board: every review takes place on the Main Machine.
    pub review: Option<u32>,
    /// Instead of `in_progress`, on the Machines with these names.
    #[serde(deserialize_with = "by_machine")]
    pub machines: BTreeMap<String, u32>,
}

impl WipLimitsConfig {
    /// The limit of a status. That of In Progress is for a Machine without one of its own.
    pub fn limit_for(&self, status: crate::domain::Status) -> Option<u32> {
        match status {
            crate::domain::Status::InProgress => self.in_progress,
            crate::domain::Status::Review => self.review,
            _ => None,
        }
    }

    /// How many items may be In Progress on `machine`: `None` for this computer while it has
    /// no name.
    pub fn in_progress_on(&self, machine: Option<&str>) -> Option<u32> {
        machine
            .and_then(|name| self.machines.get(name).copied())
            .or(self.limit_for(crate::domain::Status::InProgress))
    }
}

/// Settings by the names of Machines. A name that none can have is a mistake, and what is set
/// for it would never apply.
fn by_machine<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<BTreeMap<String, T>, D::Error> {
    let settings = BTreeMap::<String, T>::deserialize(deserializer)?;
    let checked = settings.into_iter().map(|(name, setting)| {
        let checked = crate::domain::machine_name(&name);
        let checked = checked.map_err(|error| D::Error::custom(format!("{name:?}: {error}")))?;
        Ok((checked, setting))
    });
    checked.collect()
}

/// What an agent is started as, and for a Developer Agent how hard its item is. Its arguments can
/// depend on that.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentRole {
    Developer(Difficulty),
    Reviewer,
    Finalizer,
}

/// The arguments that one kind of agent gets after those in `[agent_args]`
/// (`[extra_agent_args.KIND]`). What is not written down adds nothing.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct ExtraAgentArgs {
    pub easy: Vec<String>,
    pub medium: Vec<String>,
    pub hard: Vec<String>,
    pub review: Vec<String>,
    pub finalize: Vec<String>,
}

impl ExtraAgentArgs {
    fn of(&self, role: AgentRole) -> &[String] {
        match role {
            AgentRole::Developer(Difficulty::Easy) => &self.easy,
            AgentRole::Developer(Difficulty::Medium) => &self.medium,
            AgentRole::Developer(Difficulty::Hard) => &self.hard,
            AgentRole::Reviewer => &self.review,
            AgentRole::Finalizer => &self.finalize,
        }
    }
}

/// What the human wants of one Machine (`[machines.NAME]`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MachineConfig {
    /// From 1, the first, to 5, the last, as for items. `None` if nothing is written, which
    /// [`Self::rank`] knows what to make of.
    pub priority: Option<i64>,
    /// Whether it gets new items. What is at work there goes on either way.
    pub assign: bool,
    /// After how many minutes without it the others go on with what the Start Queue has given to
    /// it. `None` to wait for it, however long that takes. Read it through
    /// [`Self::hand_over_after`].
    pub hand_over_after_mins: Option<u32>,
    /// How hard the hardest items are that it gets. `None` if it gets all.
    #[serde(deserialize_with = "difficulty_limit")]
    pub max_difficulty: Option<Difficulty>,
    /// How the Machine is shown to the human on the board, if it is not its name. It is as
    /// [`machine_alias`] and [`guard_own_alias`] want it.
    pub alias: Option<String>,
    /// The colour of the Machine on the board, if it is not the one that the board gives it. It is
    /// as [`MachineColor`] writes it.
    pub color: Option<String>,
    /// Whether the human can change the boards of this computer on that Machine as well. It says
    /// nothing about this computer itself.
    pub may_change: bool,
}

impl Default for MachineConfig {
    fn default() -> Self {
        Self {
            priority: None,
            assign: true,
            hand_over_after_mins: None,
            max_difficulty: None,
            alias: None,
            color: None,
            may_change: false,
        }
    }
}

impl MachineConfig {
    /// The priority of a Machine without one of its own.
    const USUAL_PRIORITY: i64 = 3;

    /// Its place among the Machines: those with a lower one get new items first.
    pub fn rank(&self) -> i64 {
        self.priority.unwrap_or(Self::USUAL_PRIORITY)
    }

    /// The priority if the human has chosen another one than every Machine has.
    pub fn own_priority(&self) -> Option<i64> {
        self.priority
            .filter(|priority| *priority != Self::USUAL_PRIORITY)
    }

    /// For how long it may be Offline before the others go on with its work. `None` for as long
    /// as it takes.
    pub fn hand_over_after(&self) -> Option<SignedDuration> {
        let minutes = self.hand_over_after_mins?;
        Some(SignedDuration::from_mins(minutes.into()))
    }
}

fn difficulty_limit<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Difficulty>, D::Error> {
    let name = String::deserialize(deserializer)?;
    let limit = name.parse().map_err(|_| {
        let names = Difficulty::names();
        D::Error::custom(format!(
            "max_difficulty must be one of {names}, not {name:?}"
        ))
    })?;
    Ok(Some(limit))
}

/// For the alias or the colour of the Machine `name`.
fn wrong_look<E: Error>(name: &str, problem: &impl std::fmt::Display) -> E {
    E::custom(format!("[machines.{name}] {problem}"))
}

/// [`by_machine`] for `[machines]`. The error names the Machine, which the line that a wrong
/// number is in does not.
fn machine_settings<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<String, MachineConfig>, D::Error> {
    let mut settings: BTreeMap<String, MachineConfig> = by_machine(deserializer)?;
    for (name, machine) in &mut settings {
        let priority = machine.priority;
        if let Some(priority) = priority.filter(|priority| !(1..=5).contains(priority)) {
            return Err(D::Error::custom(format!(
                "[machines.{name}] priority must be 1 to 5, not {priority}"
            )));
        }
        if machine.hand_over_after_mins == Some(0) {
            return Err(D::Error::custom(format!(
                "[machines.{name}] hand_over_after_mins must be at least 1; leave it out to wait \
                 for the machine"
            )));
        }
        if let Some(alias) = &mut machine.alias {
            *alias = machine_alias(alias).map_err(|problem| wrong_look(name, &problem))?;
        }
        if let Some(color) = &mut machine.color {
            let chosen: MachineColor = color.parse().map_err(|error| wrong_look(name, &error))?;
            *color = chosen.to_string();
        }
    }
    let machines = settings.iter();
    let machines = machines.map(|(name, machine)| (name.as_str(), machine.alias.as_deref()));
    let machines: BTreeMap<&str, Option<&str>> = machines.collect();
    for (name, alias) in &machines {
        if let Some(alias) = alias {
            guard_own_alias(name, alias, &machines)
                .map_err(|problem| wrong_look(name, &problem))?;
        }
    }
    Ok(settings)
}

/// Controls the brief sent to a newly started agent.
///
/// Leave both fields unset for the built-in template. Set at most one:
/// `prompt_template` is inline text, `prompt_template_file` is a path read at
/// start time.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct StartConfig {
    pub prompt_template: Option<String>,
    pub prompt_template_file: Option<String>,
}

/// Policy for an agent review round.
///
/// `agent` selects the default reviewer kind; unset falls back to
/// `default_agent_kind`, then `claude`. `auto_done` is off by default: an
/// approval leaves the item in Review with an "agent approved" marker, and a
/// human accepts it. With it, an approved item is accepted as if a human had:
/// the Done gate, and the Finalizer if there is one. A rejection by a reviewer
/// that a human started never changes the status; its note stays for the human
/// to act on. `auto` turns on Automatic Review: an item that is moved to Review
/// explicitly is checked, reviewed and returned for Rework without a human,
/// `max_rework` times in a row at most. With both, no human sees an item between
/// its Completion Report and its Base Branch (ADR 0003).
///
/// `fallback_agent` reviews instead of `agent` while that has too little of its quota
/// left. Nobody records that: the quota is looked up for every Reviewer that starts.
///
/// Every field is optional so `[boards.<slug>.review]` can override single
/// settings; [`Config::review_for`] resolves the defaults.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct ReviewConfig {
    /// Herdr agent kind pre-selected by the TUI review form and
    /// `item review start`.
    pub agent: Option<String>,
    /// Default none.
    pub fallback_agent: Option<String>,
    /// Default `false`.
    pub auto: Option<bool>,
    /// Default 2; with 0, Automatic Review never returns an item.
    pub max_rework: Option<u32>,
    /// Default `false`.
    pub auto_done: Option<bool>,
}

/// The review policy in effect for one board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewSettings {
    /// Default reviewer kind: `[review] agent`, then `default_agent_kind`,
    /// then `claude`. An explicit `--agent` on the CLI or the TUI dropdown
    /// overrides it.
    pub agent: String,
    /// Who reviews while `agent` has too little of its quota left. An empty string in
    /// `[boards.<slug>.review]` turns that off for the board.
    pub fallback_agent: Option<String>,
    /// Whether Automatic Review judges what is reported.
    pub auto: bool,
    /// How often in a row Automatic Review may return an item for Rework.
    pub max_rework: u32,
    /// Whether an approved item is accepted without a human.
    pub auto_done: bool,
}

/// Settings for the Git side of an item's work.
///
/// `base_branch` is the Base Branch of the items started from now on: their
/// worktrees are cut from it and merged back into it. It used to live in
/// `[finalize]`, which still works as an alias; [`Config::base_branch_for`]
/// decides between the two.
///
/// `setup` prepares an item's worktree before its agent starts; see
/// [`Config::setup_for`].
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct WorktreeConfig {
    /// Local branch. Default: the source checkout's HEAD branch.
    pub base_branch: Option<String>,
    /// Shell command to run in the worktree. Empty disables, also for a single
    /// board while the global section sets one.
    pub setup: Option<String>,
    /// Limit in seconds for `setup`, and for copying the files named in
    /// `.worktreeinclude` (default 600).
    pub setup_timeout_secs: Option<u64>,
}

/// How to prepare the worktrees of one board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetupSettings {
    pub command: Option<String>,
    pub timeout: std::time::Duration,
}

impl Default for SetupSettings {
    fn default() -> Self {
        Config::default().setup_for("")
    }
}

/// What happens when an item is accepted from Review into Done.
///
/// With `agent` unset the move is immediate, as before. When it is set, the
/// transition starts a finalizer agent instead: the agent tests the item's
/// worktree branch together with the base branch (see
/// [`Config::base_branch_for`]), then calls `item finalize finish`. That
/// command merges into the base branch using `merge_args` (default `--no-ff`),
/// removes the Git worktree, moves the item to Done, and closes the
/// implementation workspace/tab/agent last.
/// `item move ... done --force` bypasses this gate.
///
/// Every field is optional so `[boards.<slug>.finalize]` can override single
/// settings; [`Config::finalize_for`] resolves the defaults.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct FinalizeConfig {
    /// Herdr agent kind (same names as the Start dropdown). Empty disables,
    /// also for a single board while the global section sets one.
    pub agent: Option<String>,
    /// Former place of `[worktree] base_branch`, kept as an alias.
    pub base_branch: Option<String>,
    /// Arguments for the `git merge` into the base branch. Default: `["--no-ff"]`.
    pub merge_args: Option<Vec<String>>,
    /// Whether the next item of the Merge Queue is Prepared Ahead: merged and tested on top of
    /// the one that is still being merged. Default: `false`.
    pub prepare_ahead: Option<bool>,
}

/// How long the board waits for one command that an agent runs in the background with `item
/// test`, `item review test` or `item finalize test`.
///
/// ```toml
/// [agent_tests]
/// max_mins = 90
/// ```
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct AgentTestsConfig {
    /// Minutes the board waits for one command (1..=1440, default 60).
    #[serde(deserialize_with = "agent_test_max_mins")]
    pub max_mins: Option<u64>,
}

/// The default number of minutes that the board waits for one test.
pub const DEFAULT_AGENT_TEST_MAX_MINS: u64 = 60;

/// The longest number of minutes that the board can wait for one test: one day.
pub const LONGEST_AGENT_TEST_MAX_MINS: u64 = 24 * 60;

impl AgentTestsConfig {
    /// The minutes in effect, also for a value constructed without parsing.
    pub fn max_mins(&self) -> u64 {
        self.max_mins
            .unwrap_or(DEFAULT_AGENT_TEST_MAX_MINS)
            .clamp(1, LONGEST_AGENT_TEST_MAX_MINS)
    }

    /// How long a test counts before the board takes the agent for stopped.
    pub fn limit(&self) -> SignedDuration {
        SignedDuration::from_mins(self.max_mins() as i64)
    }

    /// Whether the human has chosen another time than the default.
    pub fn is_set(&self) -> bool {
        self.limit() != crate::domain::DEFAULT_TEST_LIMIT
    }
}

fn agent_test_max_mins<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<u64>, D::Error> {
    let mins = i64::deserialize(deserializer)?;
    if !(1..=LONGEST_AGENT_TEST_MAX_MINS as i64).contains(&mins) {
        return Err(D::Error::custom(format!(
            "[agent_tests] max_mins must be 1 to {LONGEST_AGENT_TEST_MAX_MINS}, not {mins}"
        )));
    }
    Ok(Some(mins as u64))
}

/// The finalize policy in effect for one board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinalizeSettings {
    /// Finalizer kind; `None` when the gate is disabled.
    pub agent: Option<String>,
    /// Branch to merge into when the item has no recorded Base Branch; `None`
    /// means the source checkout's current one.
    pub base_branch: Option<String>,
    pub merge_args: Vec<String>,
    pub prepare_ahead: bool,
}

/// A name that is compared without regard to case or surrounding blanks.
fn lowercase(name: Option<&String>) -> String {
    name.map_or_else(String::new, |name| name.trim().to_ascii_lowercase())
}

/// A setting with surrounding blanks removed; blank counts as unset.
fn non_blank(value: Option<&String>) -> Option<String> {
    value
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// Desktop notifications when an item needs the human, sent by whoever finds out
/// first. The Facilitator has a switch of its own.
///
/// Disabled by default; `sync --notify` turns them on for that `sync`.
/// When `command` is set it is invoked as `<command> <title> <body>`; otherwise
/// the platform default is used (`osascript` on macOS, `notify-send` on Linux).
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct NotificationsConfig {
    pub enabled: bool,
    pub command: Option<String>,
}

/// Which installed requirements-workflow skill set the planner should adopt.
///
/// `Auto` detects both supported sets and prefers Matt Pocock's skills when
/// they are installed alongside Superpowers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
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

/// Built-in headless planner backends.
///
/// The backend selects both the command-line preset and the multi-turn session
/// strategy. `command`/`args` are only used in custom mode (when no backend is
/// configured), so a preset cannot silently inherit another CLI's arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PlannerBackend {
    #[default]
    Pi,
    #[serde(
        alias = "claude-code",
        alias = "claude_code",
        alias = "claudecode",
        alias = "claude code"
    )]
    Claude,
    #[serde(alias = "codex-cli")]
    Codex,
    #[serde(
        alias = "oh-my-pi",
        alias = "oh_my_pi",
        alias = "om-my-pi",
        alias = "oh my pi",
        alias = "om my pi"
    )]
    Omp,
}

/// The resolved planner kind, including the legacy custom-command mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlannerKind {
    Pi,
    Claude,
    Codex,
    Omp,
    Custom,
}

/// A planner configuration resolved to a concrete program and argument list.
#[derive(Debug, Clone)]
pub struct ResolvedPlanner {
    pub kind: PlannerKind,
    pub program: String,
    pub args: Vec<String>,
    timeout_secs: u64,
}

impl ResolvedPlanner {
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

/// Headless command that turns a requirements conversation into a sprint plan.
///
/// `backend` selects a built-in preset (`pi`, `claude`, `codex`, `omp`) and
/// takes precedence over the legacy `command`/`args` pair. Without either, the
/// planner runs `pi` in print mode. Placeholders `{session}`, `{system}` and
/// `{cwd}` are expanded in `args`; the user's message is always appended as the
/// last argument, and stdout is treated as the assistant's reply.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SprintPlannerConfig {
    /// Built-in preset. Takes precedence over `command`/`args`.
    pub backend: Option<PlannerBackend>,
    /// Custom command; only used when `backend` is unset.
    pub command: Option<String>,
    /// Custom arguments; only used when `backend` is unset.
    pub args: Option<Vec<String>>,
    pub timeout_secs: u64,
    /// Adopt `mattpocock/skills` or `superpowers` when installed.
    pub skills: SkillsMode,
}

impl Default for SprintPlannerConfig {
    fn default() -> Self {
        Self {
            backend: None,
            command: None,
            args: None,
            timeout_secs: 180,
            skills: SkillsMode::Auto,
        }
    }
}

impl SprintPlannerConfig {
    /// Resolve the configured backend to a concrete program and arguments.
    ///
    /// `backend` wins over `command`/`args`. A bare `command` keeps the
    /// historical behaviour of using the default `pi` argument list.
    pub fn resolve(&self) -> ResolvedPlanner {
        if let Some(backend) = self.backend {
            let (kind, program, args) = match backend {
                PlannerBackend::Pi => (PlannerKind::Pi, "pi", default_pi_args()),
                PlannerBackend::Claude => (PlannerKind::Claude, "claude", claude_args()),
                PlannerBackend::Codex => (PlannerKind::Codex, "codex", codex_args()),
                PlannerBackend::Omp => (PlannerKind::Omp, "omp", omp_args()),
            };
            ResolvedPlanner {
                kind,
                program: program.to_string(),
                args,
                timeout_secs: self.timeout_secs,
            }
        } else if let Some(command) = &self.command {
            ResolvedPlanner {
                kind: PlannerKind::Custom,
                program: command.clone(),
                args: self.args.clone().unwrap_or_else(default_pi_args),
                timeout_secs: self.timeout_secs,
            }
        } else if let Some(args) = &self.args {
            // Historical configs may override only the argument list.
            ResolvedPlanner {
                kind: PlannerKind::Custom,
                program: "pi".to_string(),
                args: args.clone(),
                timeout_secs: self.timeout_secs,
            }
        } else {
            ResolvedPlanner {
                kind: PlannerKind::Pi,
                program: "pi".to_string(),
                args: default_pi_args(),
                timeout_secs: self.timeout_secs,
            }
        }
    }
}

fn default_pi_args() -> Vec<String> {
    [
        "-p",
        "--no-tools",
        "--no-context-files",
        "--no-extensions",
        "--no-skills",
        "--no-prompt-templates",
        "--no-mcp",
        "--no-approve",
        "--session-id",
        "{session}",
        "--system-prompt",
        "{system}",
    ]
    .into_iter()
    .map(str::to_string)
    .collect()
}

fn omp_args() -> Vec<String> {
    [
        "-p",
        "--no-tools",
        "--no-context-files",
        "--no-extensions",
        "--no-skills",
        "--no-rules",
        "--no-lsp",
        "--session-id",
        "{session}",
        "--system-prompt",
        "{system}",
    ]
    .into_iter()
    .map(str::to_string)
    .collect()
}

fn claude_args() -> Vec<String> {
    [
        "-p",
        "--safe-mode",
        "--tools",
        "",
        "--system-prompt",
        "{system}",
        "--output-format",
        "text",
    ]
    .into_iter()
    .map(str::to_string)
    .collect()
}

fn codex_args() -> Vec<String> {
    [
        "exec",
        "--skip-git-repo-check",
        "--sandbox",
        "read-only",
        "-c",
        "approval_policy=\"never\"",
        "-c",
        "developer_instructions={system}",
    ]
    .into_iter()
    .map(str::to_string)
    .collect()
}

impl Config {
    /// Load the config for a command.
    ///
    /// A read or parse error falls back to the built-in defaults for what the human runs by
    /// hand, but it is reported on stderr and marked in [`Config::settings_unreadable`]: the
    /// steps that act by settings pause until the file is corrected.
    pub fn load() -> Self {
        Self::load_from_or_default(&plugin_config_dir().join("config.toml"))
    }

    /// [`Config::load`] for a file that is known: a file that cannot be read is reported, and
    /// the built-in defaults stand in, marked in [`Config::settings_unreadable`].
    fn load_from_or_default(path: &std::path::Path) -> Self {
        match Self::load_from(path) {
            Ok(config) => config,
            Err(error) => {
                warn_config_error(&error);
                Config {
                    settings_unreadable: true,
                    ..Config::default()
                }
            }
        }
    }

    /// Doctor-facing loader: reports read and parse errors.
    pub fn try_load() -> Result<Self, ConfigError> {
        Self::load_from(&plugin_config_dir().join("config.toml"))
    }

    pub fn load_from(path: &std::path::Path) -> Result<Self, ConfigError> {
        match Self::read_text(path)? {
            Some(raw) => Self::parse(&raw, path),
            None => Ok(Config::default()),
        }
    }

    /// The text of the file at `path`. `None` if there is no such file.
    pub fn read_text(path: &std::path::Path) -> Result<Option<String>, ConfigError> {
        match std::fs::read_to_string(path) {
            Ok(raw) => Ok(Some(raw)),
            Err(source) if source.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(source) => Err(ConfigError::Read {
                path: path.display().to_string(),
                source,
            }),
        }
    }

    /// The settings that the text `raw` of the file at `path` has.
    pub fn parse(raw: &str, path: &std::path::Path) -> Result<Self, ConfigError> {
        let mut config: Self = toml::from_str(raw).map_err(|source| {
            let (place, unknown) = mistake(raw, &source);
            ConfigError::Parse {
                path: path.display().to_string(),
                line: place.and_then(|place| {
                    let before = raw.as_bytes().get(..place.start)?;
                    Some(before.iter().filter(|byte| **byte == b'\n').count() + 1)
                }),
                unknown,
                source: Box::new(source),
            }
        })?;
        config.misplaced_keys = misplaced_keys(raw);
        Ok(config)
    }

    /// What to say about a name in `[keys]` that is no action of the board.
    pub fn unknown_key(&self, name: &str) -> Message {
        no_setting("keys", name, self.misplaced_keys.contains(name))
    }

    /// Resolve `sprint_days` within the supported range.
    pub fn sprint_days(&self) -> u32 {
        self.default_sprint_days
            .unwrap_or(14)
            .clamp(1, crate::domain::MAX_SPRINT_DAYS)
    }

    /// Resolve `[start]` into a custom prompt template.
    ///
    /// `None` means the built-in default is used. Setting both
    /// `prompt_template` and `prompt_template_file` is rejected so the choice
    /// is never ambiguous.
    pub fn start_prompt_template(&self) -> Result<Option<String>, ConfigError> {
        match (
            &self.start.prompt_template,
            &self.start.prompt_template_file,
        ) {
            (Some(_), Some(_)) => Err(ConfigError::StartTemplate(
                "set either prompt_template or prompt_template_file, not both".to_string(),
            )),
            (Some(template), None) => Ok(Some(template.clone())),
            (None, Some(path)) => {
                let template = std::fs::read_to_string(path).map_err(|source| {
                    ConfigError::StartTemplateRead {
                        path: path.clone(),
                        source,
                    }
                })?;
                Ok(Some(template))
            }
            (None, None) => Ok(None),
        }
    }

    /// What the human wants of the Machine `name`.
    pub fn machine(&self, name: &str) -> MachineConfig {
        self.machines.get(name).cloned().unwrap_or_default()
    }

    /// How the Machine `name` is shown to the human: its alias if it has one, otherwise its name.
    pub fn display_name<'a>(&'a self, name: &'a str) -> &'a str {
        let alias = self
            .machines
            .get(name)
            .and_then(|machine| machine.alias.as_deref());
        crate::domain::machine_display_name(name, alias)
    }

    /// The aliases of the Machines, by their names.
    pub fn machine_aliases(&self) -> BTreeMap<String, String> {
        let aliases = self.machines.iter();
        let alias = |(name, machine): (&String, &MachineConfig)| {
            Some((name.clone(), machine.alias.clone()?))
        };
        aliases.filter_map(alias).collect()
    }

    /// The names of the Machines that may change the boards of this computer.
    pub fn allowed_machines(&self) -> BTreeSet<String> {
        let machines = self.machines.iter();
        let allowed = machines.filter(|(_, machine)| machine.may_change);
        allowed.map(|(name, _)| name.clone()).collect()
    }

    /// The colours that the human has chosen for Machines, by their names.
    pub fn machine_colors(&self) -> BTreeMap<String, String> {
        let colors = self.machines.iter();
        let color = |(name, machine): (&String, &MachineConfig)| {
            Some((name.clone(), machine.color.clone()?))
        };
        colors.filter_map(color).collect()
    }

    /// Whether the human has written down a priority for any Machine, also the usual one.
    pub fn ranks_machines(&self) -> bool {
        let mut machines = self.machines.values();
        machines.any(|machine| machine.priority.is_some())
    }

    /// The native arguments of an agent of this kind, unless whoever starts it has given others.
    /// Nothing else decides about them.
    pub fn agent_args_for(&self, kind: &str, role: AgentRole) -> Vec<String> {
        let mut args = self.agent_args.get(kind).cloned().unwrap_or_default();
        if let Some(extra) = self.extra_agent_args.get(kind) {
            args.extend_from_slice(extra.of(role));
        }
        args
    }

    /// How `item` of `board` is worked on. Whatever is about a single item asks this one.
    pub fn workspace_mode_of(&self, board: &Board, item: &Item) -> WorkspaceMode {
        self.workspace_mode_for(&board.slug).for_item(item)
    }

    /// Workspace mode for a board: `[boards.<slug>] workspace_mode`, else the
    /// global one. An item can differ from it, see [`Self::workspace_mode_of`].
    pub fn workspace_mode_for(&self, board_slug: &str) -> WorkspaceMode {
        self.boards
            .get(board_slug)
            .and_then(|overrides| overrides.workspace_mode.as_deref())
            .or(self.workspace_mode.as_deref())
            .map(WorkspaceMode::parse)
            .unwrap_or_default()
    }

    /// The configured base branch of a board, or `None` for the source
    /// checkout's current branch.
    ///
    /// The board's sections win over the global ones, and in each of the two
    /// `[worktree]` wins over its alias in `[finalize]`. The first one written
    /// decides, so a board can set `""` to go back to the default.
    pub fn base_branch_for(&self, board_slug: &str) -> Option<String> {
        let board = self.boards.get(board_slug);
        non_blank(
            board
                .and_then(|board| board.worktree.base_branch.as_ref())
                .or_else(|| board.and_then(|board| board.finalize.base_branch.as_ref()))
                .or(self.worktree.base_branch.as_ref())
                .or(self.finalize.base_branch.as_ref()),
        )
    }

    /// Worktree setup for a board: `[boards.<slug>.worktree]` merged field by
    /// field over `[worktree]`, then the defaults.
    pub fn setup_for(&self, board_slug: &str) -> SetupSettings {
        let board = self.boards.get(board_slug).map(|board| &board.worktree);
        let timeout = board
            .and_then(|board| board.setup_timeout_secs)
            .or(self.worktree.setup_timeout_secs)
            .unwrap_or(600);
        SetupSettings {
            command: non_blank(
                board
                    .and_then(|board| board.setup.as_ref())
                    .or(self.worktree.setup.as_ref()),
            ),
            timeout: std::time::Duration::from_secs(timeout.clamp(1, 7200)),
        }
    }

    /// Review policy for a board: `[boards.<slug>.review]` merged field by
    /// field over `[review]`, then the defaults.
    pub fn review_for(&self, board_slug: &str) -> ReviewSettings {
        let board = self.boards.get(board_slug).map(|board| &board.review);
        ReviewSettings {
            agent: non_blank(
                board
                    .and_then(|board| board.agent.as_ref())
                    .or(self.review.agent.as_ref()),
            )
            .or_else(|| self.default_agent_kind.clone())
            .unwrap_or_else(|| "claude".to_string()),
            fallback_agent: non_blank(
                board
                    .and_then(|board| board.fallback_agent.as_ref())
                    .or(self.review.fallback_agent.as_ref()),
            ),
            auto: board
                .and_then(|board| board.auto)
                .or(self.review.auto)
                .unwrap_or(false),
            max_rework: board
                .and_then(|board| board.max_rework)
                .or(self.review.max_rework)
                .unwrap_or(2),
            auto_done: board
                .and_then(|board| board.auto_done)
                .or(self.review.auto_done)
                .unwrap_or(false),
        }
    }

    /// Finalize policy for a board: `[boards.<slug>.finalize]` merged field by
    /// field over `[finalize]`, then the defaults.
    pub fn finalize_for(&self, board_slug: &str) -> FinalizeSettings {
        let board = self.boards.get(board_slug).map(|board| &board.finalize);
        FinalizeSettings {
            agent: non_blank(
                board
                    .and_then(|board| board.agent.as_ref())
                    .or(self.finalize.agent.as_ref()),
            ),
            base_branch: self.base_branch_for(board_slug),
            merge_args: board
                .and_then(|board| board.merge_args.clone())
                .or_else(|| self.finalize.merge_args.clone())
                .filter(|args| !args.is_empty())
                .unwrap_or_else(|| vec!["--no-ff".to_string()]),
            prepare_ahead: board
                .and_then(|board| board.prepare_ahead)
                .or(self.finalize.prepare_ahead)
                .unwrap_or(false),
        }
    }

    /// Language used for built-in agent briefs and expected agent replies.
    pub fn agent_language(&self) -> AgentLanguage {
        AgentLanguage::parse(self.agent_language.as_deref())
    }

    /// How long the board waits for one command that an agent runs in the background.
    pub fn agent_test_limit(&self) -> SignedDuration {
        self.agent_tests.limit()
    }

    /// The minutes of [`Config::agent_test_limit`].
    pub fn agent_test_max_mins(&self) -> u64 {
        self.agent_tests.max_mins()
    }

    /// Definition of Done for a board: its `[boards.<slug>.dod]` override,
    /// else the global `[dod]`.
    pub fn dod_for(&self, board_slug: &str) -> &DodConfig {
        self.boards
            .get(board_slug)
            .and_then(|overrides| overrides.dod.as_ref())
            .unwrap_or(&self.dod)
    }

    /// How many runs of checks may go on at the same time on this computer, whichever boards
    /// they are for: `[dod] max_running`. `None` if there is no limit.
    ///
    /// A board has none of its own, also if it has another Definition of Done, and neither has
    /// an item that another Machine has dispatched to this computer.
    pub fn max_running_checks(&self) -> Option<u32> {
        self.dod.max_running.map(|max| max.max(1))
    }

    /// Facilitator settings for a board: `[boards.<slug>.facilitator]` merged
    /// field by field over `[facilitator]`, then the defaults.
    pub fn facilitator_for(&self, board_slug: &str) -> FacilitatorSettings {
        match self
            .boards
            .get(board_slug)
            .and_then(|overrides| overrides.facilitator.as_ref())
        {
            Some(board) => board.over(&self.facilitator).resolve(),
            None => self.facilitator.resolve(),
        }
    }

    /// Whether any board can have a Facilitator.
    pub fn facilitator_in_use(&self) -> bool {
        self.facilitator.resolve().enabled
            || self
                .boards
                .keys()
                .any(|slug| self.facilitator_for(slug).enabled)
    }

    /// Definition of Ready for a board: its override, else the global `[dor]`.
    pub fn dor_for(&self, board_slug: &str) -> &DorConfig {
        self.boards
            .get(board_slug)
            .and_then(|overrides| overrides.dor.as_ref())
            .unwrap_or(&self.dor)
    }
}

/// Report a broken config once per process and explain the fallback.
///
/// Commands load the config more than once; repeating the same warning for each
/// load would drown the actual message.
fn warn_config_error(error: &ConfigError) {
    static WARNED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    if WARNED.set(()).is_ok() {
        eprintln!("warning: {error}");
        eprintln!(
            "warning: continuing with built-in defaults; config.toml settings are ignored; \
             dispatch, queued starts and Base Branch reporting are paused until config.toml is \
             corrected (workspace_mode falls back to \"shared\")"
        );
    }
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn env_path(key: &str) -> Option<PathBuf> {
    std::env::var_os(key).map(PathBuf::from)
}

/// The Herdr binary used for all CLI calls. Herdr injects this for plugins.
#[cfg(not(test))]
pub fn herdr_bin_path() -> String {
    std::env::var("HERDR_BIN_PATH").unwrap_or_else(|_| "herdr".to_string())
}

/// Unit tests may run inside Herdr. They must not reach that session, only the
/// stand-in that a test sets for its own thread.
#[cfg(test)]
pub fn herdr_bin_path() -> String {
    TEST_HERDR_BIN.with_borrow(Clone::clone)
}

#[cfg(test)]
thread_local! {
    pub static TEST_HERDR_BIN: std::cell::RefCell<String> =
        std::cell::RefCell::new("no-herdr-in-unit-tests".to_string());
}

/// The socket of the Herdr server that the `herdr` command talks to from here.
/// Outside Herdr that is the session `HERDR_SESSION`, or the default one.
///
/// Every Herdr session is a server of its own and numbers its panes from
/// `w1:p1`, while all of them share this plugin and its database.
pub fn socket_path() -> PathBuf {
    if let Some(socket) = env_path("HERDR_SOCKET_PATH") {
        return socket;
    }
    let herdr = xdg_config_home().join("herdr");
    match env_path("HERDR_SESSION") {
        Some(session) if session.as_os_str() != "default" => {
            herdr.join("sessions").join(session).join("herdr.sock")
        }
        _ => herdr.join("herdr.sock"),
    }
}

/// Where Herdr creates the worktrees of all repositories, each as `REPOSITORY/BRANCH`.
pub fn herdr_worktrees() -> PathBuf {
    let settings = env_path("HERDR_CONFIG_PATH")
        .unwrap_or_else(|| xdg_config_home().join("herdr").join("config.toml"));
    herdr_worktrees_in(
        &std::fs::read_to_string(settings).unwrap_or_default(),
        &home_dir(),
    )
}

/// The same for somebody with this `home` and these `settings` of Herdr. It uses the default if it
/// cannot read them, and so does this if they name a directory that depends on where Herdr runs.
fn herdr_worktrees_in(settings: &str, home: &Path) -> PathBuf {
    let settings: toml::Table = toml::from_str(settings).unwrap_or_default();
    let directory = settings
        .get("worktrees")
        .and_then(|worktrees| worktrees.get("directory")?.as_str());
    let path = directory.map(|directory| match directory.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => PathBuf::from(directory),
    });
    path.filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.join(".herdr").join("worktrees"))
}

/// What the user calls the Herdr session that listens on `socket`.
pub fn session_name(socket: &str) -> String {
    let dir = Path::new(socket)
        .parent()
        .filter(|_| socket.ends_with("/herdr.sock"));
    let name = |dir: Option<&Path>| Some(dir?.file_name()?.to_string_lossy().into_owned());
    match (name(dir.and_then(Path::parent)), name(dir)) {
        (Some(parent), Some(session)) if parent == "sessions" => session,
        (_, Some(dir)) if dir == "herdr" => "default".to_string(),
        _ => socket.to_string(),
    }
}

pub fn xdg_config_home() -> PathBuf {
    env_path("XDG_CONFIG_HOME")
        .filter(|dir| dir.is_absolute())
        .unwrap_or_else(|| home_dir().join(".config"))
}

const CONFIG_DIR: &str = "HERDR_PLUGIN_CONFIG_DIR";
const STATE_DIR: &str = "HERDR_PLUGIN_STATE_DIR";

pub fn plugin_config_dir() -> PathBuf {
    env_path(CONFIG_DIR).unwrap_or_else(default_config_dir)
}

pub fn plugin_state_dir() -> PathBuf {
    env_path(STATE_DIR).unwrap_or_else(default_state_dir)
}

/// Whether this is the state directory of the live board.
pub fn state_dir_is_default() -> bool {
    plugin_state_dir() == default_state_dir()
}

fn default_config_dir() -> PathBuf {
    home_dir()
        .join(".config/herdr/plugins/config")
        .join(PLUGIN_ID)
}

fn default_state_dir() -> PathBuf {
    home_dir()
        .join(".local/state/herdr/plugins")
        .join(PLUGIN_ID)
}

/// The directories that the environment moves away from their default place, as
/// variables for a process that does not inherit it.
pub fn moved_plugin_dirs() -> Vec<(&'static str, PathBuf)> {
    [
        (STATE_DIR, default_state_dir()),
        (CONFIG_DIR, default_config_dir()),
    ]
    .into_iter()
    .filter_map(|(name, default)| {
        let dir = env_path(name).filter(|dir| *dir != default)?;
        Some((name, std::path::absolute(&dir).unwrap_or(dir)))
    })
    .collect()
}

/// Whether the environment names the state directory, as Herdr does for
/// plugins. Otherwise it is the default one, which holds the live board.
pub fn state_dir_is_set() -> bool {
    env_path(STATE_DIR).is_some()
}

/// Held while the pane of a board is opened, moved, or closed around it.
#[cfg(not(test))]
pub fn board_pane_lock() -> PathBuf {
    plugin_state_dir().join("board-pane.lock")
}

/// Unit tests must not hold up the board of whoever runs them.
#[cfg(test)]
pub fn board_pane_lock() -> PathBuf {
    std::env::temp_dir().join("herdr-scrum-tests-board-pane.lock")
}

/// Where a text from the human's editor is kept until it is saved.
#[cfg(not(test))]
pub fn unsaved_dir() -> PathBuf {
    plugin_state_dir().join("unsaved")
}

/// Unit tests must not find the texts of whoever runs them.
#[cfg(test)]
pub fn unsaved_dir() -> PathBuf {
    std::env::temp_dir().join("herdr-scrum-tests-unsaved")
}

pub fn db_path() -> PathBuf {
    plugin_state_dir().join("scrum.db")
}

/// Small per-conversation markers for planner backends whose session API is
/// not a single fixed argument list (`claude`, `codex`).
pub fn planner_state_dir() -> PathBuf {
    plugin_state_dir().join("planner")
}

/// Codex's state directory; rollout files live under `sessions/`.
pub fn codex_home() -> PathBuf {
    env_path("CODEX_HOME").unwrap_or_else(|| home_dir().join(".codex"))
}

pub fn context_json() -> Option<String> {
    std::env::var("HERDR_PLUGIN_CONTEXT_JSON").ok()
}

#[cfg(test)]
mod tests {
    #[test]
    fn herdr_creates_its_worktrees_where_its_settings_say() {
        let home = Path::new("/home/me");
        let place = |settings: &str| herdr_worktrees_in(settings, home);
        let default = home.join(".herdr/worktrees");
        let set = |directory: &str| format!("[worktrees]\ndirectory = \"{directory}\"\n");

        assert_eq!(place("onboarding = false\n"), default);
        assert_eq!(place(&set("~/trees")), home.join("trees"));
        assert_eq!(place(&set("/trees")), Path::new("/trees"));
        // Herdr goes on with its defaults, or where it happens to run.
        for odd in ["not = toml = at all", "worktrees = 1", &set("trees")] {
            assert_eq!(place(odd), default, "{odd}");
        }
    }

    use super::*;

    #[test]
    fn a_session_has_the_name_that_herdr_lists() {
        for (socket, name) in [
            ("/home/me/.config/herdr/herdr.sock", "default"),
            ("/home/me/.config/herdr/sessions/work/herdr.sock", "work"),
            // Whoever set `HERDR_SOCKET_PATH` to these knows them by the path.
            ("/tmp/work.sock", "/tmp/work.sock"),
            ("/tmp/work/herdr.sock", "/tmp/work/herdr.sock"),
            ("herdr.sock", "herdr.sock"),
        ] {
            assert_eq!(session_name(socket), name);
        }
    }

    #[test]
    fn sprint_planner_defaults_to_pi_headless() {
        let planner = SprintPlannerConfig::default().resolve();
        assert_eq!(planner.kind, PlannerKind::Pi);
        assert_eq!(planner.program, "pi");
        assert!(planner.args.iter().any(|arg| arg == "-p"));
        assert!(planner.args.iter().any(|arg| arg == "{session}"));
        assert!(planner.args.iter().any(|arg| arg == "{system}"));
    }

    #[test]
    fn backend_presets_resolve_to_the_right_commands() {
        let cases = [
            ("pi", PlannerKind::Pi, "pi", "--no-tools"),
            ("claude", PlannerKind::Claude, "claude", "--safe-mode"),
            ("codex", PlannerKind::Codex, "codex", "exec"),
            ("omp", PlannerKind::Omp, "omp", "--no-tools"),
        ];
        for (value, kind, program, marker) in cases {
            let config: Config =
                toml::from_str(&format!("[sprint_planner]\nbackend = \"{value}\"\n"))
                    .expect("config");
            let planner = config.sprint_planner.resolve();
            assert_eq!(planner.kind, kind, "backend {value}");
            assert_eq!(planner.program, program, "backend {value}");
            assert!(
                planner.args.iter().any(|arg| arg == marker),
                "backend {value}"
            );
        }
    }

    #[test]
    fn backend_aliases_parse() {
        let cases = [
            ("claude-code", PlannerKind::Claude),
            ("claude code", PlannerKind::Claude),
            ("oh-my-pi", PlannerKind::Omp),
            ("om my pi", PlannerKind::Omp),
        ];
        for (value, expected) in cases {
            let config: Config =
                toml::from_str(&format!("[sprint_planner]\nbackend = \"{value}\"\n"))
                    .expect("config");
            assert_eq!(config.sprint_planner.resolve().kind, expected);
        }
    }

    #[test]
    fn backend_wins_over_a_legacy_command() {
        let config: Config = toml::from_str(
            r#"
            [sprint_planner]
            backend = "claude"
            command = "ignored"
            args = ["ignored"]
            "#,
        )
        .expect("config");

        let planner = config.sprint_planner.resolve();
        assert_eq!(planner.kind, PlannerKind::Claude);
        assert_eq!(planner.program, "claude");
        assert!(planner.args.iter().any(|arg| arg == "--safe-mode"));
        assert!(!planner.args.iter().any(|arg| arg == "ignored"));
    }

    #[test]
    fn sprint_planner_can_be_overridden_as_a_custom_command() {
        let config: Config = toml::from_str(
            r#"
            [sprint_planner]
            command = "my-agent"
            args = ["--print", "--session", "{session}"]
            timeout_secs = 30
            "#,
        )
        .expect("config");

        let planner = config.sprint_planner.resolve();
        assert_eq!(planner.kind, PlannerKind::Custom);
        assert_eq!(planner.program, "my-agent");
        assert_eq!(planner.args, vec!["--print", "--session", "{session}"]);
        assert_eq!(planner.timeout().as_secs(), 30);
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

        let planner = config.sprint_planner.resolve();
        assert_eq!(planner.kind, PlannerKind::Custom);
        assert_eq!(planner.program, "claude");
        assert_eq!(planner.args, default_pi_args());
    }

    #[test]
    fn sprint_planner_keeps_custom_args_without_a_command() {
        let config: Config = toml::from_str(
            r#"
            [sprint_planner]
            args = ["--print", "{system}"]
            "#,
        )
        .expect("config");

        let planner = config.sprint_planner.resolve();
        assert_eq!(planner.kind, PlannerKind::Custom);
        assert_eq!(planner.program, "pi");
        assert_eq!(planner.args, vec!["--print", "{system}"]);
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
        let config = SprintPlannerConfig {
            command: Some("echo".to_string()),
            args: Some(vec![
                "{session}".to_string(),
                "{system}".to_string(),
                "{cwd}".to_string(),
            ]),
            ..SprintPlannerConfig::default()
        };

        let args =
            config
                .resolve()
                .expand_args("s1", "be helpful", std::path::Path::new("/tmp/repo"));
        assert_eq!(args, vec!["s1", "be helpful", "/tmp/repo"]);
    }

    #[test]
    fn dod_parses_with_board_overrides() {
        let config: Config = toml::from_str(
            r#"
            [dod]
            items = [
              { text = "Tests pass", check = "cargo test" },
              { text = "CHANGELOG updated" },
            ]
            enforce = "block"

            [boards.docs.dod]
            items = [{ text = "Spelling checked" }]
            "#,
        )
        .expect("config");
        let global = config.dod_for("other");
        assert_eq!(global.items.len(), 2);
        assert_eq!(global.enforce, crate::domain::Enforce::Block);
        assert!(global.gate_active());
        assert!(global.problems().is_empty());
        let docs = config.dod_for("docs");
        assert_eq!(docs.items.len(), 1);
        assert_eq!(docs.enforce, crate::domain::Enforce::Warn);
        assert!(!docs.gate_active());
        assert_eq!(config.max_running_checks(), None);
    }

    /// A board that replaces the whole section neither has a limit of its own nor lifts the one
    /// that is about all boards.
    #[test]
    fn only_the_global_section_limits_the_checks() {
        for (text, limit) in [
            (
                "[dod]\nmax_running = 2\n[boards.docs.dod]\nitems = []",
                Some(2),
            ),
            (
                "[dod]\nmax_running = 2\n[boards.docs.dod]\nmax_running = 1",
                Some(2),
            ),
            ("[boards.docs.dod]\nmax_running = 1", None),
            // Nothing would ever run.
            ("[dod]\nmax_running = 0", Some(1)),
        ] {
            let config: Config = toml::from_str(text).expect("config");
            assert_eq!(config.max_running_checks(), limit, "{text}");
        }
    }

    #[test]
    fn facilitator_is_off_by_default_with_default_thresholds() {
        let settings = Config::default().facilitator_for("any");
        assert!(!settings.enabled);
        assert_eq!(settings.standup_at, Some(jiff::civil::time(9, 0, 0, 0)));
        assert_eq!(settings.approval_after, jiff::SignedDuration::from_mins(10));
        assert_eq!(
            settings.impediment_after,
            jiff::SignedDuration::from_hours(4)
        );
        assert_eq!(
            settings.aging_after,
            Some(jiff::SignedDuration::from_hours(48))
        );
        assert_eq!(settings.refine_below, 3);
        assert!(Config::default().facilitator.problems().is_empty());
    }

    #[test]
    fn facilitator_board_overrides_merge_field_by_field() {
        let config: Config = toml::from_str(
            r#"
            [facilitator]
            enabled = true
            standup_at = "08:45"
            approval_after_mins = 5

            [boards.docs.facilitator]
            standup_at = "off"
            impediment_after_hours = 1
            aging_after_hours = 0
            refine_below = 5

            [boards.quiet.facilitator]
            enabled = false
            aging_after_hours = 12
            refine_below = 0
            "#,
        )
        .expect("config");

        let global = config.facilitator_for("other");
        assert!(global.enabled);
        assert_eq!(global.standup_at, Some(jiff::civil::time(8, 45, 0, 0)));
        assert_eq!(global.approval_after, jiff::SignedDuration::from_mins(5));
        assert_eq!(
            global.aging_after,
            Some(jiff::SignedDuration::from_hours(48))
        );
        assert_eq!(global.refine_below, 3);

        let docs = config.facilitator_for("docs");
        assert!(docs.enabled, "an override that omits `enabled` inherits it");
        assert_eq!(docs.standup_at, None, "\"off\" disables the daily standup");
        assert_eq!(docs.approval_after, jiff::SignedDuration::from_mins(5));
        assert_eq!(docs.impediment_after, jiff::SignedDuration::from_hours(1));
        assert_eq!(docs.aging_after, None, "0 turns the aging reminder off");
        assert_eq!(docs.refine_below, 5);

        assert!(!config.facilitator_for("quiet").enabled);
        assert_eq!(
            config.facilitator_for("quiet").aging_after,
            Some(jiff::SignedDuration::from_hours(12))
        );
        assert_eq!(
            config.facilitator_for("quiet").refine_below,
            0,
            "0 turns the refinement reminder off"
        );
    }

    #[test]
    fn facilitator_reports_problems() {
        let config: Config = toml::from_str(
            r#"
            [facilitator]
            standup_at = "9am"
            approval_after_mins = 0
            impediment_after_hours = 0
            "#,
        )
        .expect("config");
        let problems = config.facilitator.problems();
        assert_eq!(problems.len(), 3, "problems: {problems:?}");
        assert!(problems[0].contains("standup_at"), "{problems:?}");
        // A bad value falls back to the default instead of disabling the rule.
        let settings = config.facilitator_for("any");
        assert_eq!(settings.standup_at, Some(jiff::civil::time(9, 0, 0, 0)));
        assert_eq!(settings.approval_after, jiff::SignedDuration::from_mins(10));
        assert_eq!(
            settings.impediment_after,
            jiff::SignedDuration::from_hours(4)
        );
        assert_eq!(
            settings.aging_after,
            Some(jiff::SignedDuration::from_hours(48))
        );
        assert_eq!(settings.refine_below, 3);
        assert!(
            config
                .facilitator
                .problems()
                .iter()
                .all(|it| !it.contains("aging"))
        );
    }

    #[test]
    fn dod_reports_problems_and_rejects_bad_enforce() {
        let config: Config = toml::from_str(
            r#"
            [dod]
            items = [{ text = "" }, { text = "A" }, { text = "a", check = " " }]
            enforce = "block"
            "#,
        )
        .expect("config");
        let problems = config.dod.problems();
        assert!(
            problems.iter().any(|p| p.contains("empty text")),
            "{problems:?}"
        );
        assert!(
            problems.iter().any(|p| p.contains("listed twice")),
            "{problems:?}"
        );
        assert!(
            problems.iter().any(|p| p.contains("empty check")),
            "{problems:?}"
        );
        assert!(
            problems.iter().any(|p| p.contains("no effect")),
            "{problems:?}"
        );
        assert!(toml::from_str::<Config>("[dod]\nenforce = \"maybe\"\n").is_err());
    }

    #[test]
    fn dor_rules_report_what_an_item_misses() {
        let config: Config = toml::from_str(
            r#"
            [dor]
            require_acceptance = true
            require_points = true
            require_dependencies_done = true
            max_points = 8
            "#,
        )
        .expect("config");
        let dor = config.dor_for("any");
        assert!(dor.is_active());
        let mut item: crate::domain::Item = serde_json::from_value(serde_json::json!({
            "id": 1, "board_id": 1, "key": "S-1", "kind": "task", "title": "t",
            "description": null, "acceptance": "  ", "status": "backlog",
            "priority": 3, "points": 13, "sprint_id": null, "workspace_id": null,
            "pane_id": null, "tab_id": null, "agent_name": null, "blocked_by": null,
            "labels": [], "external_ref": null, "created_at": "", "updated_at": "",
            "completed_at": null
        }))
        .expect("item");
        let problems = dor.problems_for(&item, 1);
        assert_eq!(problems.len(), 3, "{problems:?}");
        assert_eq!(problems[0].to_string(), "no acceptance criteria");
        assert_eq!(problems[1].to_string(), "13 points is above 8; split it");
        assert_eq!(problems[2].to_string(), "1 open dependency");
        item.acceptance = Some("works".to_string());
        item.points = Some(3);
        assert!(dor.problems_for(&item, 0).is_empty());
        assert!(!Config::default().dor.is_active());
    }

    #[test]
    fn agent_test_limit_defaults_to_an_hour_and_parses() {
        let defaults = Config::default();
        assert_eq!(defaults.agent_tests.max_mins(), 60);
        assert_eq!(defaults.agent_test_limit(), SignedDuration::from_mins(60));
        assert!(!defaults.agent_tests.is_set());

        let config: Config = toml::from_str("[agent_tests]\nmax_mins = 90\n").expect("config");
        assert_eq!(config.agent_tests.max_mins(), 90);
        assert_eq!(config.agent_test_limit(), SignedDuration::from_mins(90));
        assert!(config.agent_tests.is_set());

        for mins in [1, 1440] {
            let toml = format!("[agent_tests]\nmax_mins = {mins}\n");
            let config: Config = toml::from_str(&toml).expect("config");
            assert_eq!(config.agent_tests.max_mins(), mins);
        }
    }

    #[test]
    fn an_agent_test_limit_out_of_range_names_the_allowed_range() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        for given in ["0", "1441", "-1"] {
            let toml = format!("[agent_tests]\nmax_mins = {given}\n");
            std::fs::write(&path, &toml).expect("write");
            let error = Config::load_from(&path).expect_err("a wrong value");
            let ConfigError::Parse { source, .. } = &error else {
                panic!("{error}");
            };
            assert_eq!(
                source.message(),
                format!("[agent_tests] max_mins must be 1 to 1440, not {given}"),
                "{given}: {error}"
            );
        }
    }

    #[test]
    fn load_from_reports_malformed_toml() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "not = [valid").expect("write");
        let error = Config::load_from(&path).expect_err("must fail");
        assert!(error.to_string().contains("parse"), "{error}");
    }

    #[test]
    fn a_file_that_cannot_be_read_is_marked_as_unreadable_defaults() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[machines.mini\nbroken = ").expect("write");
        let fallback = Config::load_from_or_default(&path);
        assert!(fallback.settings_unreadable);

        std::fs::write(&path, "[machines.mini]\nalias = \"M4\"\n").expect("write");
        let config = Config::load_from_or_default(&path);
        assert!(!config.settings_unreadable);
        assert_eq!(
            config.machine_aliases().get("mini").map(String::as_str),
            Some("M4")
        );

        // A missing file is no mistake: there are simply no settings.
        let missing = Config::load_from_or_default(&dir.path().join("missing.toml"));
        assert!(!missing.settings_unreadable);
    }

    #[test]
    fn load_from_rejects_unknown_keys() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "workspace_modee = \"shared\"\n").expect("write");
        assert!(Config::load_from(&path).is_err());
    }

    #[test]
    fn a_mistake_in_the_file_has_a_line() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        for (text, line, unknown) in [
            (
                "workspace_modee = \"shared\"\n",
                1,
                Some("there is no setting `workspace_modee`"),
            ),
            (
                "# 说明\n\n[ui]\nmouse = true\ntheem = \"dark\"\n",
                5,
                Some("`[ui]` has no setting `theem`"),
            ),
            (
                "[boards.api.review]\nagnet = \"x\"\n",
                2,
                Some("`[boards.api.review]` has no setting `agnet`"),
            ),
            ("[ui]\nmouse = \"yes\"\n[keys]\n", 2, None),
            ("[ui]\n\nmouse =\n", 3, None),
            ("[ui]\nmouse = true\nmouse = false", 3, None),
            ("[ui]\ncolumns = [\"ready\"", 2, None),
        ] {
            std::fs::write(&path, text).expect("write");
            let error = Config::load_from(&path).expect_err("must fail");
            let shown = error.to_string();
            let ConfigError::Parse {
                line: found,
                unknown: said,
                ..
            } = error
            else {
                panic!("{error}");
            };
            assert_eq!(found, Some(line), "{text}");
            let said = said.map(|it| it.to_string());
            assert_eq!(said.as_deref(), unknown, "{text}");
            // A command and `doctor` say it as well, and then the details as for any mistake.
            let details = format!("TOML parse error at line {line}, ");
            let first = unknown.map_or_else(String::new, |unknown| format!("{unknown}\n"));
            let start = format!("parse {}: {first}{details}", path.display());
            assert!(shown.starts_with(&start), "{shown}");
        }
    }

    #[test]
    fn a_setting_in_a_section_that_lacks_it_is_told_where_it_belongs() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        let said = |text: &str| {
            std::fs::write(&path, text).expect("write");
            let error = Config::load_from(&path).expect_err("must fail");
            let ConfigError::Parse { unknown, .. } = error else {
                panic!("{error}");
            };
            unknown.map(|it| it.to_string())
        };
        let language = "agent_language = \"zh\"\n";
        for (text, section, name) in [
            (
                format!("[machines.vps]\npriority = 1\n{language}"),
                "machines.vps",
                "agent_language",
            ),
            (
                format!("# 说明\n  [ boards . \"my api\" ] # mine\n{language}[ui]\n"),
                "boards.\"my api\"",
                "agent_language",
            ),
            (
                format!("[[dod.items]]\ntext = \"a\"\n[[dod.items]]\ntext = \"b\"\n{language}"),
                "dod.items",
                "agent_language",
            ),
            (
                "[boards.api]\nreview = { default_sprint_days = 7 }\n".to_string(),
                "boards.api.review",
                "default_sprint_days",
            ),
            // A section can be written like this above the first `[...]` as well.
            (
                "[machines.vps]\nui.locale = \"zh\"\n".to_string(),
                "machines.vps",
                "ui",
            ),
            // Any name could be right here, but not the value.
            (
                format!("[agent_args]\nclaude = []\n{language}"),
                "agent_args",
                "agent_language",
            ),
            (
                format!("[extra_agent_args]\n{language}"),
                "extra_agent_args",
                "agent_language",
            ),
            (
                format!("[extra_agent_args.pi]\neasy = []\n{language}"),
                "extra_agent_args.pi",
                "agent_language",
            ),
            (
                format!("[wip_limits.machines]\n{language}"),
                "wip_limits.machines",
                "agent_language",
            ),
        ] {
            let expected =
                format!("`[{section}]` has no setting `{name}`; move it above the first `[...]`");
            assert_eq!(said(&text), Some(expected), "{text}");
        }

        for (text, expected) in [
            // It is above the first `[...]`, or is one itself.
            (
                "machines.vps.agent_language = \"zh\"\n[ui]\n",
                Some("`[machines.vps]` has no setting `agent_language`"),
            ),
            (
                "[ui]\n[machines.vps.keys]\nhelp = \"K\"\n",
                Some("`[machines.vps]` has no setting `keys`"),
            ),
            // The board can have this setting, and an agent this name.
            ("[boards.api]\nworkspace_mode = 3\n", None),
            ("[agent_args]\nclaude = \"--verbose\"\n", None),
        ] {
            assert_eq!(said(text).as_deref(), expected, "{text}");
        }
    }

    #[test]
    fn a_limit_that_is_a_setting_of_the_whole_file_is_told_where_it_belongs() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        let said = |text: &str| {
            std::fs::write(&path, text).expect("write");
            let error = Config::load_from(&path).expect_err("must fail");
            let ConfigError::Parse { line, unknown, .. } = error else {
                panic!("{error}");
            };
            (line, unknown.map(|it| it.to_string()))
        };
        let expected = "`[wip_limits.machines]` has no setting `default_sprint_days`; move it \
                        above the first `[...]`";
        for (text, line) in [
            (
                "[wip_limits]\nreview = 2\n[wip_limits.machines]\nmini = 2\n\
                 default_sprint_days = 7\n[ui]\n",
                5,
            ),
            (
                "[wip_limits]\nmachines = { mini = 2, default_sprint_days = 7 }\n",
                2,
            ),
        ] {
            assert_eq!(said(text), (Some(line), Some(expected.to_string())));
        }

        for text in [
            // The error is about this name.
            "[wip_limits.machines]\n\"Mac mini\" = 3\ndefault_sprint_days = 7\n",
            // It is above the first `[...]`.
            "wip_limits.machines.default_sprint_days = 7\n[ui]\n",
        ] {
            assert_eq!(said(text).1, None, "{text}");
        }
    }

    #[test]
    fn a_wrong_name_in_keys_leaves_the_file_valid() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        let named = |text: &str| {
            std::fs::write(&path, text).expect("write");
            let config = Config::load_from(&path).expect("a valid file");
            let names = ["workspace_mode", "strat"];
            names.map(|name| config.unknown_key(name).to_string())
        };
        let misplaced = "`[keys]` has no setting `workspace_mode`; move it above the first `[...]`";
        let wrong = "`[keys]` has no setting `workspace_mode`";
        let typo = "`[keys]` has no setting `strat`";
        for (text, expected) in [
            (
                "[keys]\nstrat = \"x\"\nworkspace_mode = \"worktree\"\n",
                misplaced,
            ),
            // These are above the first `[...]` already.
            ("keys.workspace_mode = \"worktree\"\n[ui]\n", wrong),
            ("keys = { workspace_mode = \"worktree\" }\n[ui]\n", wrong),
        ] {
            assert_eq!(named(text), [expected, typo], "{text}");
        }
    }

    #[test]
    fn cards_glide_unless_the_config_says_otherwise() {
        for (toml, expected) in [
            ("", true),
            ("animations = true", true),
            ("animations = false", false),
        ] {
            let ui: UiConfig = toml::from_str(toml).expect("config");
            assert_eq!(ui.animations_enabled(), expected, "{toml}");
        }
    }

    #[test]
    fn what_waits_until_the_board_opens_again_is_named() {
        let ui = |toml: &str| toml::from_str::<UiConfig>(toml).expect("config");
        let opened_with = ui("theme = \"dark\"\n");
        for (now, waiting) in [
            ("theme = \"dark\"\nlocale = \"en\"\nmouse = true", vec![]),
            ("theme = \"dark\"\ndiff_command = \"delta\"", vec![]),
            ("theme = \"dark\"\nanimations = false", vec![]),
            ("", vec!["theme"]),
            (
                "locale = \"zh\"\nmouse = false\ncolumns = [\"ready\"]\ndetails = true\n\
                 refresh_secs = 5",
                vec![
                    "theme",
                    "locale",
                    "mouse",
                    "columns",
                    "details",
                    "refresh_secs",
                ],
            ),
        ] {
            assert_eq!(ui(now).waiting_since(&opened_with), waiting, "{now}");
        }
    }

    #[test]
    fn load_from_treats_a_missing_file_as_defaults() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = Config::load_from(&dir.path().join("missing.toml")).expect("default");
        assert_eq!(config.workspace_mode_for("any"), WorkspaceMode::Shared);
    }

    #[test]
    fn an_item_that_always_has_a_worktree_does_not_go_by_its_board() {
        let config: Config = toml::from_str(
            "workspace_mode = \"per-item\"\n[boards.docs]\nworkspace_mode = \"shared\"\n",
        )
        .expect("config");
        // As a backup of an earlier version has it.
        let mut item: Item = serde_json::from_value(serde_json::json!({
            "id": 1, "board_id": 1, "key": "S-1", "kind": "task", "title": "t",
            "description": null, "acceptance": null, "status": "ready", "priority": 3,
            "points": null, "sprint_id": null, "workspace_id": null, "pane_id": null,
            "tab_id": null, "agent_name": null, "blocked_by": null, "labels": [],
            "external_ref": null, "created_at": "", "updated_at": "", "completed_at": null
        }))
        .expect("item");
        let [docs, api] = ["docs", "api"].map(|slug| Board {
            id: 1,
            slug: slug.to_string(),
            name: slug.to_string(),
            repo_root: None,
            workspace_id: None,
            created_at: String::new(),
            archived_at: None,
        });

        let modes = |item: &Item| [&docs, &api].map(|it| config.workspace_mode_of(it, item));
        assert_eq!(
            modes(&item),
            [WorkspaceMode::Shared, WorkspaceMode::PerItem]
        );
        item.always_worktree = true;
        assert_eq!(modes(&item), [WorkspaceMode::Worktree; 2]);
    }

    #[test]
    fn workspace_mode_parses_aliases_and_dedicated_modes() {
        for value in ["worktree", "work-tree", "git-worktree", "git_worktree"] {
            assert_eq!(
                WorkspaceMode::parse(value),
                WorkspaceMode::Worktree,
                "{value}"
            );
        }
        assert_eq!(WorkspaceMode::parse("per-item"), WorkspaceMode::PerItem);
        assert_eq!(WorkspaceMode::parse("bogus"), WorkspaceMode::Shared);

        assert!(!WorkspaceMode::Shared.is_dedicated());
        assert!(WorkspaceMode::PerItem.is_dedicated());
        assert!(WorkspaceMode::Worktree.is_dedicated());
    }

    #[test]
    fn workspace_mode_can_be_set_per_board() {
        let config: Config = toml::from_str(
            r#"
            workspace_mode = "worktree"

            [boards.docs]
            workspace_mode = "shared"

            [boards.api.worktree]
            base_branch = "develop"
            "#,
        )
        .expect("config");
        assert_eq!(config.workspace_mode_for("docs"), WorkspaceMode::Shared);
        assert_eq!(config.workspace_mode_for("api"), WorkspaceMode::Worktree);
        assert_eq!(config.workspace_mode_for("other"), WorkspaceMode::Worktree);
    }

    #[test]
    fn base_branch_prefers_the_board_then_the_worktree_section() {
        let base = |toml: &str| {
            toml::from_str::<Config>(toml)
                .expect("config")
                .base_branch_for("demo")
        };
        let global_alias = "[finalize]\nbase_branch = \"old\"\n";
        let global = "[worktree]\nbase_branch = \"main\"\n";
        let board_alias = "[boards.demo.finalize]\nbase_branch = \"board-old\"\n";
        let board = "[boards.demo.worktree]\nbase_branch = \" develop \"\n";

        assert_eq!(base(""), None);
        assert_eq!(base(global_alias).as_deref(), Some("old"));
        assert_eq!(
            base(&format!("{global_alias}{global}")).as_deref(),
            Some("main"),
            "[worktree] wins over its alias"
        );
        assert_eq!(
            base(&format!("{global}{board_alias}")).as_deref(),
            Some("board-old"),
            "a board's alias wins over the global section"
        );
        assert_eq!(
            base(&format!("{global_alias}{global}{board_alias}{board}")).as_deref(),
            Some("develop")
        );
        assert_eq!(
            base(&format!(
                "{global}[boards.demo.worktree]\nbase_branch = \"\"\n"
            )),
            None,
            "a board can go back to the current branch"
        );
        assert_eq!(
            base(&format!(
                "{global}[boards.other.worktree]\nbase_branch = \"develop\"\n"
            ))
            .as_deref(),
            Some("main"),
            "another board's override does not apply"
        );
    }

    #[test]
    fn setup_can_be_set_changed_and_turned_off_per_board() {
        let config: Config = toml::from_str(
            r#"
            [worktree]
            setup = " pnpm install "
            setup_timeout_secs = 60

            [boards.api.worktree]
            setup = "cargo fetch"

            [boards.slow.worktree]
            setup_timeout_secs = 0

            [boards.docs.worktree]
            setup = ""
            "#,
        )
        .expect("config");
        let setup = |slug: &str| {
            let setup = config.setup_for(slug);
            (setup.command, setup.timeout.as_secs())
        };

        assert_eq!(setup("other"), (Some("pnpm install".to_string()), 60));
        assert_eq!(setup("api"), (Some("cargo fetch".to_string()), 60));
        assert_eq!(setup("slow"), (Some("pnpm install".to_string()), 1));
        assert_eq!(setup("docs"), (None, 60));
        let default = SetupSettings::default();
        assert_eq!((default.command, default.timeout.as_secs()), (None, 600));
    }

    #[test]
    fn review_and_finalize_board_overrides_merge_field_by_field() {
        let config: Config = toml::from_str(
            r#"
            [review]
            agent = "codex"
            auto_done = true

            [finalize]
            agent = "claude"
            base_branch = "main"
            merge_args = ["--no-ff", "--log"]
            prepare_ahead = true

            [boards.docs.review]
            auto_done = false

            [boards.docs.finalize]
            merge_args = ["--ff-only"]
            prepare_ahead = false

            [boards.quiet.review]
            agent = "pi"

            [boards.quiet.finalize]
            agent = ""
            "#,
        )
        .expect("config");

        let docs = config.review_for("docs");
        assert_eq!(docs.agent, "codex", "an unset field is inherited");
        assert!(!docs.auto_done, "a board can turn auto_done off again");
        let docs = config.finalize_for("docs");
        assert_eq!(docs.agent.as_deref(), Some("claude"));
        assert_eq!(docs.base_branch.as_deref(), Some("main"));
        assert_eq!(docs.merge_args, vec!["--ff-only"]);
        assert!(!docs.prepare_ahead, "a board can turn it off again");

        let quiet = config.review_for("quiet");
        assert_eq!(quiet.agent, "pi");
        assert!(quiet.auto_done);
        let quiet = config.finalize_for("quiet");
        assert_eq!(quiet.agent, None, "an empty agent disables the gate");
        assert_eq!(quiet.merge_args, vec!["--no-ff", "--log"]);

        let other = config.finalize_for("other");
        assert_eq!(other.agent.as_deref(), Some("claude"));
        assert_eq!(other.merge_args, vec!["--no-ff", "--log"]);
        assert!(other.prepare_ahead);
    }

    #[test]
    fn board_overrides_reject_unknown_keys() {
        for body in [
            "[boards.demo]\nworkspace_modee = \"shared\"\n",
            "[boards.demo.worktree]\nbranch = \"main\"\n",
            "[boards.demo.review]\nautodone = true\n",
        ] {
            assert!(toml::from_str::<Config>(body).is_err(), "{body}");
        }
    }

    #[test]
    fn finalize_defaults_to_disabled_and_parses() {
        let defaults = Config::default().finalize_for("any");
        assert!(defaults.agent.is_none());
        assert!(defaults.base_branch.is_none());
        assert_eq!(defaults.merge_args, vec!["--no-ff"]);
        assert!(!defaults.prepare_ahead);

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            "[finalize]\nagent = \"codex\"\nbase_branch = \"main\"\nmerge_args = [\"--squash\"]\n",
        )
        .expect("write");
        let config = Config::load_from(&path).expect("config");
        let finalize = config.finalize_for("any");
        assert_eq!(finalize.agent.as_deref(), Some("codex"));
        assert_eq!(finalize.base_branch.as_deref(), Some("main"));
        assert_eq!(finalize.merge_args, vec!["--squash"]);
    }

    #[test]
    fn agent_language_defaults_to_english_and_parses() {
        assert_eq!(Config::default().agent_language(), AgentLanguage::English);
        assert_eq!(AgentLanguage::parse(Some("  ")), AgentLanguage::English);

        let cases = [
            ("en", AgentLanguage::English),
            ("English", AgentLanguage::English),
            ("zh", AgentLanguage::Chinese),
            ("zh-CN", AgentLanguage::Chinese),
            ("中文", AgentLanguage::Chinese),
            ("Japanese", AgentLanguage::Other("Japanese".to_string())),
        ];
        for (value, expected) in cases {
            assert_eq!(AgentLanguage::parse(Some(value)), expected, "{value}");
        }

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "agent_language = \"zh\"\n").expect("write");
        let config = Config::load_from(&path).expect("config");
        assert_eq!(config.agent_language(), AgentLanguage::Chinese);
    }

    #[test]
    fn agent_language_directive_matches_the_language() {
        assert!(AgentLanguage::English.reply_directive().is_none());
        assert!(
            AgentLanguage::Chinese
                .reply_directive()
                .expect("chinese")
                .contains("中文")
        );
        assert!(
            AgentLanguage::Other("Japanese".to_string())
                .reply_directive()
                .expect("other")
                .contains("Japanese")
        );
    }

    #[test]
    fn review_auto_done_defaults_off_and_parses() {
        assert!(!Config::default().review_for("any").auto_done);

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[review]\nauto_done = true\n").expect("write");
        let config = Config::load_from(&path).expect("config");
        assert!(config.review_for("any").auto_done);
    }

    #[test]
    fn a_board_can_turn_automatic_review_and_acceptance_off_one_by_one() {
        let default = Config::default().review_for("any");
        assert!(!default.auto && !default.auto_done);
        let config: Config = toml::from_str(
            r#"
            [review]
            auto = true
            auto_done = true

            [boards.docs.review]
            auto = false

            [boards.careful.review]
            auto_done = false
            "#,
        )
        .expect("config");
        for (slug, auto, auto_done) in [
            ("any", true, true),
            ("docs", false, true),
            ("careful", true, false),
        ] {
            let review = config.review_for(slug);
            assert_eq!((review.auto, review.auto_done), (auto, auto_done), "{slug}");
        }
    }

    #[test]
    fn the_number_of_automatic_reworks_is_limited_per_board() {
        assert_eq!(Config::default().review_for("any").max_rework, 2);
        let config: Config =
            toml::from_str("[review]\nmax_rework = 3\n[boards.docs.review]\nmax_rework = 0\n")
                .expect("config");
        assert_eq!(config.review_for("any").max_rework, 3);
        assert_eq!(config.review_for("docs").max_rework, 0);
    }

    #[test]
    fn review_agent_defaults_to_claude_and_parses() {
        assert_eq!(Config::default().review_for("any").agent, "claude");

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[review]\nagent = \"  codex  \"\n").expect("write");
        let config = Config::load_from(&path).expect("config");
        assert_eq!(config.review_for("any").agent, "codex");
    }

    #[test]
    fn a_board_can_have_its_own_fallback_for_the_reviewer_or_none() {
        assert_eq!(Config::default().review_for("any").fallback_agent, None);
        let config: Config = toml::from_str(
            "[review]\nagent = \"codex\"\nfallback_agent = \" pi \"\n\
             [boards.docs.review]\nfallback_agent = \"claude\"\n\
             [boards.careful.review]\nfallback_agent = \"\"\n",
        )
        .expect("config");
        for (slug, fallback) in [
            ("any", Some("pi")),
            ("docs", Some("claude")),
            ("careful", None),
        ] {
            let review = config.review_for(slug);
            assert_eq!(review.agent, "codex");
            assert_eq!(review.fallback_agent.as_deref(), fallback, "{slug}");
        }
    }

    #[test]
    fn review_agent_falls_back_to_the_default_agent_kind() {
        let config: Config = toml::from_str("default_agent_kind = \"pi\"\n").expect("config");
        assert_eq!(config.review_for("any").agent, "pi");

        let config: Config =
            toml::from_str("default_agent_kind = \"pi\"\n[review]\nagent = \"claude\"\n")
                .expect("config");
        assert_eq!(config.review_for("any").agent, "claude");

        let config: Config = toml::from_str("[review]\nagent = \"   \"\n").expect("config");
        assert_eq!(config.review_for("any").agent, "claude");
    }

    #[test]
    fn parses_backup_defaults_and_clamps() {
        let defaults = Config::default();
        assert!(defaults.backup.dir.is_none());
        assert_eq!(defaults.backup.interval_hours(), 24);
        assert_eq!(defaults.backup.keep(), 7);

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            "[backup]\ndir = \"backups\"\ninterval_hours = 0\nkeep = 999\n",
        )
        .expect("write");
        let config = Config::load_from(&path).expect("config");
        assert_eq!(config.backup.dir.as_deref(), Some("backups"));
        assert_eq!(config.backup.interval_hours(), 1);
        assert_eq!(config.backup.keep(), 100);
    }

    #[test]
    fn custom_columns_are_parsed_and_deduplicated() {
        let mut ui = UiConfig::default();
        assert_eq!(ui.columns(), crate::domain::Status::BOARD.to_vec());

        ui.columns = Some(vec![
            "done".to_string(),
            "ready".to_string(),
            "bogus".to_string(),
            "done".to_string(),
        ]);
        assert_eq!(
            ui.columns(),
            vec![crate::domain::Status::Done, crate::domain::Status::Ready]
        );
    }

    #[test]
    fn ui_locale_defaults_and_parses() {
        assert_eq!(UiConfig::default().locale(), "en");

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[ui]\nlocale = \"zh\"\n").expect("write");
        let config = Config::load_from(&path).expect("config");
        assert_eq!(config.ui.locale(), "zh");
    }

    #[test]
    fn a_blank_diff_command_means_the_default() {
        let mut ui = UiConfig::default();
        assert_eq!(ui.diff_command(), "git diff {base}...{branch}");
        ui.diff_command = Some("  ".to_string());
        assert_eq!(ui.diff_command(), "git diff {base}...{branch}");
        ui.diff_command = Some("tig {base}..{branch}\n".to_string());
        assert_eq!(ui.diff_command(), "tig {base}..{branch}");
    }

    #[test]
    fn ui_theme_defaults_and_parses() {
        assert_eq!(UiConfig::default().theme(), "default");

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[ui]\ntheme = \"mono\"\n").expect("write");
        let config = Config::load_from(&path).expect("config");
        assert_eq!(config.ui.theme(), "mono");

        for (written, counts) in [
            ("  ", "default"),
            (" Light ", "light"),
            ("monochrome", "mono"),
            ("tokyo-night", "default"),
        ] {
            let theme = Some(written.to_string());
            let ui = UiConfig {
                theme,
                ..UiConfig::default()
            };
            assert_eq!(ui.theme(), counts, "{written:?}");
        }
    }

    #[test]
    fn a_language_has_several_names_and_an_unknown_one_means_english() {
        for (written, counts) in [
            ("ZH-cn", "zh"),
            (" chinese", "zh"),
            ("", "en"),
            ("fr", "en"),
        ] {
            let locale = Some(written.to_string());
            let ui = UiConfig {
                locale,
                ..UiConfig::default()
            };
            assert_eq!(ui.locale(), counts, "{written:?}");
        }
    }

    #[test]
    fn ui_defaults_to_ten_seconds_and_mouse_on() {
        let ui = UiConfig::default();
        assert_eq!(ui.refresh_interval(), std::time::Duration::from_secs(10));
        assert!(ui.mouse_enabled());
        assert!(!ui.details);
    }

    #[test]
    fn ui_config_parses_and_clamps() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[ui]\nrefresh_secs = 0\nmouse = false\n").expect("write");
        let config = Config::load_from(&path).expect("config");
        assert_eq!(
            config.ui.refresh_interval(),
            std::time::Duration::from_secs(1)
        );
        assert!(!config.ui.mouse_enabled());

        std::fs::write(&path, "[ui]\nrefresh_secs = 9999\ndetails = true\n").expect("write");
        let config = Config::load_from(&path).expect("config");
        assert_eq!(
            config.ui.refresh_interval(),
            std::time::Duration::from_secs(300)
        );
        assert!(config.ui.mouse_enabled());
        assert!(config.ui.details);
    }

    #[test]
    fn parses_wip_limits_for_known_statuses() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[wip_limits]\nin_progress = 2\nreview = 4\n").expect("write");
        let config = Config::load_from(&path).expect("config");
        assert_eq!(
            config
                .wip_limits
                .limit_for(crate::domain::Status::InProgress),
            Some(2)
        );
        assert_eq!(
            config.wip_limits.limit_for(crate::domain::Status::Review),
            Some(4)
        );
        assert_eq!(
            config.wip_limits.limit_for(crate::domain::Status::Ready),
            None
        );
    }

    #[test]
    fn a_machine_can_have_a_wip_limit_of_its_own() {
        let limits = |toml: &str| toml::from_str::<Config>(toml).expect("config").wip_limits;
        let machines = "[wip_limits.machines]\nmini = 2\n";
        let both = limits(&format!("[wip_limits]\nin_progress = 4\n{machines}"));
        assert_eq!(both.in_progress_on(Some("mini")), Some(2));
        assert_eq!(both.in_progress_on(Some("air")), Some(4));
        assert_eq!(both.in_progress_on(None), Some(4));

        let only_mini = limits(machines);
        assert_eq!(only_mini.in_progress_on(Some("mini")), Some(2));
        assert_eq!(only_mini.in_progress_on(Some("air")), None);
        assert_eq!(only_mini.in_progress_on(None), None);
    }

    #[test]
    fn a_wip_limit_for_a_name_that_no_machine_can_have_is_an_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        let limits = "[wip_limits]\nin_progress = 4\n[wip_limits.machines]\nmini = 2\n";
        std::fs::write(&path, format!("{limits}\"Mac mini\" = 3\n")).expect("write");
        let error = Config::load_from(&path).expect_err("a wrong name");
        let ConfigError::Parse { source, .. } = &error else {
            panic!("{error}");
        };
        assert_eq!(
            source.message(),
            "\"Mac mini\": the name of a machine must be 1 to 32 lowercase letters, digits or \
             hyphens"
        );
    }

    #[test]
    fn a_machine_has_a_priority_and_can_be_excluded() {
        let toml = "[machines.studio]\npriority = 1\n[machines.vps]\nassign = false\n";
        let config: Config = toml::from_str(toml).expect("config");
        for (name, rank, assign) in [("studio", 1, true), ("vps", 3, false), ("air", 3, true)] {
            let machine = config.machine(name);
            assert_eq!((machine.rank(), machine.assign), (rank, assign), "{name}");
        }
        assert_eq!(config.machine("studio").own_priority(), Some(1));
        assert_eq!(config.machine("vps").own_priority(), None);
        assert!(Config::default().machines.is_empty());
    }

    #[test]
    fn a_machine_can_be_limited_to_easier_items() {
        let toml = "[machines.studio]\nmax_difficulty = \"medium\"\n[machines.vps]\npriority = 1\n\
                    max_difficulty = \"Easy\"\n[machines.mini]\nassign = false\n";
        let config: Config = toml::from_str(toml).expect("config");
        for (name, limit) in [
            ("studio", Some(Difficulty::Medium)),
            ("vps", Some(Difficulty::Easy)),
            ("mini", None),
            ("air", None),
        ] {
            assert_eq!(config.machine(name).max_difficulty, limit, "{name}");
        }
        let only_limited = "[machines.studio]\nmax_difficulty = \"medium\"\n";
        let config: Config = toml::from_str(only_limited).expect("config");
        assert!(config.machine("studio").assign && !config.ranks_machines());
    }

    #[test]
    fn a_wrong_difficulty_of_a_machine_says_where_it_is() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        for (given, expected) in [
            (
                "\"tricky\"",
                "max_difficulty must be one of easy, medium, hard, not \"tricky\"",
            ),
            (
                "\"\"",
                "max_difficulty must be one of easy, medium, hard, not \"\"",
            ),
            ("3", "invalid type: integer `3`, expected a string"),
        ] {
            let toml = "[machines.air]\nmax_difficulty = \"easy\"\n[machines.vps]\nassign = true\n";
            std::fs::write(&path, format!("{toml}max_difficulty = {given}\n")).expect("write");
            let error = Config::load_from(&path).expect_err("a wrong setting");
            let ConfigError::Parse { line, source, .. } = &error else {
                panic!("{error}");
            };
            assert_eq!((*line, source.message()), (Some(5), expected), "{error}");
        }
    }

    /// Whoever writes `priority = 3` wants the queue to choose, although that is what every
    /// Machine has.
    #[test]
    fn the_usual_priority_counts_as_well_once_it_is_written_down() {
        let ranks = |toml: &str| {
            let config: Config = toml::from_str(toml).expect("config");
            assert_eq!(config.machine("air").rank(), 3);
            assert_eq!(config.machine("air").own_priority(), None);
            config.ranks_machines()
        };
        assert!(ranks("[machines.air]\npriority = 3\n"));
        assert!(!ranks("[machines.air]\nassign = false\n"));
        assert!(!ranks(""));
    }

    const ROLES: [AgentRole; 5] = [
        AgentRole::Developer(Difficulty::Easy),
        AgentRole::Developer(Difficulty::Medium),
        AgentRole::Developer(Difficulty::Hard),
        AgentRole::Reviewer,
        AgentRole::Finalizer,
    ];

    #[test]
    fn the_arguments_of_an_agent_depend_on_what_it_is_for() {
        let config = "[agent_args]\nclaude = [\"--yes\"]\ncodex = [\"--search\"]\n\
                      [extra_agent_args.claude]\neasy = [\"--effort\", \"low\"]\n\
                      medium = [\"-m\"]\nhard = [\"-h\"]\nreview = [\"-r\"]\nfinalize = [\"-f\"]\n\
                      [extra_agent_args.pi]\nreview = [\"--thinking\", \"high\"]\n";
        let config: Config = toml::from_str(config).expect("config");
        let of = |kind| ROLES.map(|role| config.agent_args_for(kind, role).join(" "));
        let claude = [
            "--yes --effort low",
            "--yes -m",
            "--yes -h",
            "--yes -r",
            "--yes -f",
        ];
        assert_eq!(of("claude"), claude);
        assert_eq!(of("codex"), ["--search"; 5]);
        assert_eq!(of("pi"), ["", "", "", "--thinking high", ""]);
        assert_eq!(of("omp"), [""; 5]);
    }

    #[test]
    fn a_wrong_name_among_the_extra_arguments_says_which_ones_there_are() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        let toml = "[extra_agent_args.claude]\neasy = []\nhardd = [\"--effort\", \"xhigh\"]\n";
        std::fs::write(&path, toml).expect("write");
        let error = Config::load_from(&path).expect_err("a wrong name");
        let shown = error.to_string();
        for part in [
            "`[extra_agent_args.claude]` has no setting `hardd`",
            "at line 3, ",
            "expected one of `easy`, `medium`, `hard`, `review`, `finalize`",
        ] {
            assert!(shown.contains(part), "{part}: {shown}");
        }
    }

    #[test]
    fn a_machine_can_have_an_alias_to_show() {
        let toml = "[machines.next-m6]\nalias = \"  M6 主机  \"\n[machines.mini]\n";
        let config: Config = toml::from_str(toml).expect("config");
        assert_eq!(config.machine("next-m6").alias.as_deref(), Some("M6 主机"));
        assert_eq!(config.display_name("next-m6"), "M6 主机");
        assert_eq!(config.display_name("mini"), "mini");
        assert_eq!(config.machine("mini").alias, None);
        // Ten Chinese characters take twenty columns.
        let widest = "一二三四五六七八九十";
        let config: Config = toml::from_str(&format!("[machines.air]\nalias = \"{widest}\"\n"))
            .expect("the widest alias");
        assert_eq!(config.machine("air").alias.as_deref(), Some(widest));
    }

    #[test]
    fn a_wrong_alias_says_which_machine_and_what_is_wrong() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        for (toml, expected) in [
            (
                "[machines.vps]\nalias = \"   \"\n".to_string(),
                "[machines.vps] alias must not be empty",
            ),
            (
                "[machines.vps]\nalias = \"a\\tb\"\n".to_string(),
                "[machines.vps] alias must not contain control characters",
            ),
            (
                format!("[machines.vps]\nalias = \"{}\"\n", "x".repeat(21)),
                "[machines.vps] alias must be at most 20 columns wide, not 21",
            ),
            (
                format!("[machines.vps]\nalias = \"{}\"\n", "一二三四五六七八九十十"),
                "[machines.vps] alias must be at most 20 columns wide, not 22",
            ),
            (
                "[machines.air]\nalias = \"M6\"\n[machines.vps]\nalias = \"M6\"\n".to_string(),
                "[machines.vps] alias \"M6\" is already the alias of air",
            ),
            (
                "[machines.air]\nalias = \"mini\"\n[machines.mini]\n".to_string(),
                "[machines.air] alias must not be the name of another machine: mini",
            ),
        ] {
            std::fs::write(&path, &toml).expect("write");
            let error = Config::load_from(&path).expect_err("a wrong alias");
            let ConfigError::Parse { source, .. } = &error else {
                panic!("{error}");
            };
            assert_eq!(source.message(), expected, "{toml}\n{error}");
        }
    }

    #[test]
    fn a_machine_can_have_a_color_on_the_board() {
        let toml = "[machines.next-m6]\nalias = \"M6\"\ncolor = \"Violet\"\n\
                    [machines.air]\ncolor = \"#A98bfb\"\n[machines.mini]\n\
                    [machines.vps]\ncolor = \"violet\"\n";
        let config: Config = toml::from_str(toml).expect("config");
        let colors = [("air", "#a98bfb"), ("next-m6", "violet"), ("vps", "violet")];
        let colors = colors.map(|(name, color)| (name.to_string(), color.to_string()));
        assert_eq!(config.machine_colors(), colors.into());
        assert_eq!(config.machine("mini").color, None);
    }

    #[test]
    fn a_wrong_color_says_which_machine_and_what_it_can_be() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        for wrong in ["", "red", "#fff", "a98bfb"] {
            let toml =
                format!("[machines.air]\ncolor = \"sky\"\n[machines.vps]\ncolor = \"{wrong}\"\n");
            std::fs::write(&path, &toml).expect("write");
            let error = Config::load_from(&path).expect_err("a wrong colour");
            let ConfigError::Parse { source, .. } = &error else {
                panic!("{error}");
            };
            let expected = format!(
                "[machines.vps] color must be one of cyan, sky, blue, violet, lavender, pink, teal, \
                 mint, indigo, purple, magenta, rose, coral, orange, brown, silver, or like \
                 \"#a98bfb\", not \"{wrong}\""
            );
            assert_eq!(source.message(), expected, "{error}");
        }
    }

    #[test]
    fn a_wrong_setting_of_a_machine_says_which_one_it_is() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        let priority = |given: &str| {
            let error = format!("[machines.vps] priority must be 1 to 5, not {given}");
            (format!("[machines.vps]\npriority = {given}\n"), error)
        };
        let name = "\"Mac mini\": the name of a machine must be 1 to 32 lowercase letters, \
                    digits or hyphens";
        for (toml, expected) in [
            priority("0"),
            priority("6"),
            priority("-1"),
            priority("300"),
            (
                "[machines.\"Mac mini\"]\nassign = false\n".to_string(),
                name.to_string(),
            ),
            (
                "[machines.vps]\nasign = false\n".to_string(),
                "unknown field `asign`, expected one of `priority`, `assign`, \
                 `hand_over_after_mins`, `max_difficulty`, `alias`, `color`, `may_change`"
                    .to_string(),
            ),
        ] {
            let toml = format!("[machines.air]\npriority = 5\n{toml}");
            std::fs::write(&path, &toml).expect("write");
            let error = Config::load_from(&path).expect_err("a wrong setting");
            let ConfigError::Parse { source, .. } = &error else {
                panic!("{error}");
            };
            assert_eq!(source.message(), expected, "{toml}\n{error}");
        }
    }

    #[test]
    fn start_template_defaults_to_none() {
        assert!(
            Config::default()
                .start_prompt_template()
                .expect("default")
                .is_none()
        );
    }

    #[test]
    fn start_template_accepts_an_inline_template() {
        let mut config = Config::default();
        config.start.prompt_template = Some("hello {key}".to_string());
        assert_eq!(
            config.start_prompt_template().expect("inline").as_deref(),
            Some("hello {key}")
        );
    }

    #[test]
    fn start_template_rejects_two_sources() {
        let mut config = Config::default();
        config.start.prompt_template = Some("inline".to_string());
        config.start.prompt_template_file = Some("/tmp/other.md".to_string());
        let error = config
            .start_prompt_template()
            .expect_err("two sources must fail");
        assert!(error.to_string().contains("not both"), "{error}");
    }

    #[test]
    fn start_template_reads_a_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("brief.md");
        std::fs::write(&path, "custom {key}\n").expect("write");
        let mut config = Config::default();
        config.start.prompt_template_file = Some(path.display().to_string());
        assert_eq!(
            config.start_prompt_template().expect("file").as_deref(),
            Some("custom {key}\n")
        );
    }

    /// `[extra_agent_args]` has a section per kind, unlike `[agent_args]`; a list or a string
    /// written where the section goes is told so, with its line.
    #[test]
    fn a_kind_written_directly_under_extra_agent_args_is_told_to_use_a_section() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        let expected = "`[extra_agent_args]` has no setting `claude`; write a section \
                        `[extra_agent_args.claude]` with `easy`, `medium`, `hard`, `review` or \
                        `finalize`";
        for (text, line) in [
            ("[extra_agent_args]\nclaude = [\"--effort\", \"high\"]\n", 2),
            ("[extra_agent_args]\nclaude = \"--effort high\"\n", 2),
            (
                "# mine\n[ui]\ntheme = \"dark\"\n\n[extra_agent_args]\nclaude = [\n  \
                 \"--effort\",\n  \"high\",\n]\n",
                7,
            ),
        ] {
            std::fs::write(&path, text).expect("write");
            let error = Config::load_from(&path).expect_err("a list or a string");
            let ConfigError::Parse {
                line: found,
                unknown,
                ..
            } = &error
            else {
                panic!("{error}");
            };
            assert_eq!(*found, Some(line), "{text}");
            assert_eq!(
                unknown.as_ref().map(ToString::to_string),
                Some(expected.to_string()),
                "{text}\n{error}"
            );
            let details = format!("TOML parse error at line {line}, ");
            assert!(error.to_string().contains(&details), "{text}\n{error}");
        }

        // The kind is named as the human wrote it, also when it needs quoting.
        let quoted = "[extra_agent_args]\n\"my kind\" = [\"--x\"]\n";
        std::fs::write(&path, quoted).expect("write");
        let error = Config::load_from(&path).expect_err("a list");
        let said = error.to_string();
        assert!(
            said.contains(
                "`[extra_agent_args]` has no setting `\"my kind\"`; write a section \
                 `[extra_agent_args.\"my kind\"]`"
            ),
            "{said}"
        );

        // Other mistakes keep what serde says, and the right form parses as before.
        for (text, line, message) in [
            (
                "[extra_agent_args]\nclaude = 3\n",
                2,
                "invalid type: integer `3`, expected struct ExtraAgentArgs",
            ),
            (
                "[extra_agent_args.claude]\neasy = \"--effort\"\n",
                2,
                "invalid type: string \"--effort\", expected a sequence",
            ),
        ] {
            std::fs::write(&path, text).expect("write");
            let error = Config::load_from(&path).expect_err("a wrong value");
            let ConfigError::Parse {
                line: found,
                unknown,
                source,
                ..
            } = &error
            else {
                panic!("{error}");
            };
            assert_eq!(*found, Some(line), "{text}");
            assert_eq!(*unknown, None, "{text}");
            assert_eq!(source.message(), message, "{text}");
        }
        let correct = "[extra_agent_args.claude]\neasy = [\"--effort\", \"low\"]\n\
                       [extra_agent_args.pi]\nreview = [\"--thinking\", \"high\"]\n";
        let config: Config = toml::from_str(correct).expect("the right form");
        let easy = config.agent_args_for("claude", AgentRole::Developer(Difficulty::Easy));
        assert_eq!(easy.join(" "), "--effort low");
        let review = config.agent_args_for("pi", AgentRole::Reviewer);
        assert_eq!(review.join(" "), "--thinking high");
    }

    #[test]
    fn start_template_reports_a_missing_file() {
        let mut config = Config::default();
        config.start.prompt_template_file = Some("/nonexistent/brief.md".to_string());
        let error = config
            .start_prompt_template()
            .expect_err("missing file must fail");
        assert!(error.to_string().contains("brief.md"), "{error}");
    }
}
