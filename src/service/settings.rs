//! Every setting of `config.toml`: what it can be, what it is now, and where that is set.
//!
//! What a setting is for is only in the documentation, see [`table`]. Here is how its value is
//! found. A test makes sure that both have each setting that [`Config`] knows.

mod table;

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::path::Path;

use serde::{Serialize, Serializer};
use toml::{Table, Value};

use self::table::Row;
use super::start::default_agent_kind;
use crate::config::{BoardOverrides, Config, ConfigError, PlannerBackend};
use crate::domain::keys::{KEY_NAMES, NO_KEY};
use crate::domain::{Difficulty, Keymap, Status};

/// One setting. The names of the fields are those of `--json`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Setting {
    /// With its section, such as `[review] auto_done`. A name that the human chooses is in angle
    /// brackets: `[machines.<name>] alias`.
    pub name: String,
    #[serde(flatten)]
    pub now: Now,
    pub default: Option<Value>,
    /// The default in words, also if it is no value.
    pub default_text: String,
    /// What can be written, in words.
    pub values: String,
    pub description: String,
    /// What is set, for a setting whose name the human chooses. That one has no value itself.
    pub entries: Vec<Entry>,
}

/// What is set under a name that the human has chosen.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Entry {
    pub name: String,
    #[serde(flatten)]
    pub now: Now,
    pub default: Option<Value>,
}

/// What a setting is now.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Now {
    /// What counts. `None` if that is nothing.
    pub value: Option<Value>,
    /// `None` if nobody can know the value.
    pub source: Option<Source>,
    /// What is written in the file, if something else counts: a number that is too large, for
    /// example, or a name that does not exist.
    pub written: Option<Value>,
}

/// Where a value is from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Default,
    /// What `config.toml` says for all boards.
    File,
    /// What it says for the board with this slug.
    Board(String),
}

impl Source {
    /// What `--json` has, in every language.
    pub fn as_text(&self) -> String {
        match self {
            Self::Default => "default".to_string(),
            Self::File => "config.toml".to_string(),
            Self::Board(slug) => format!("[boards.{}]", written_key(slug)),
        }
    }
}

impl Serialize for Source {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.as_text())
    }
}

/// What somebody asked for is no setting.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum UnknownSetting {
    #[error(
        "there is no setting or section `{name}`; {}",
        where_to_look(.similar)
    )]
    NoSuchName { name: String, similar: Vec<String> },
    #[error(
        "config.toml sets nothing for `{name}`; `herdr-scrum config list {section}` has what can be \
         set there"
    )]
    NotSet { name: String, section: String },
}

fn where_to_look(similar: &[String]) -> String {
    if similar.is_empty() {
        return "`herdr-scrum config list` has them all".to_string();
    }
    let similar: Vec<String> = similar.iter().map(|name| format!("`{name}`")).collect();
    format!("did you mean {}?", similar.join(" or "))
}

/// The config file, with the value of every setting.
pub struct SettingsFile {
    /// Whether there is one.
    pub exists: bool,
    /// Why it cannot be read. Nobody knows the values then.
    pub problem: Option<ConfigError>,
    config: Config,
    /// What counts where nothing is set.
    defaults: Config,
    /// What is written in the file. Empty if that cannot be read.
    written: Table,
}

/// Where a value is wanted: for which board, and under which name if the human chooses it.
#[derive(Clone, Copy)]
struct At<'a> {
    /// The slugs under which the settings of the board are written, its own first. Empty for
    /// all boards.
    boards: &'a [&'a str],
    name: &'a str,
}

impl<'a> At<'a> {
    /// The slug under which the merged settings of the board stand.
    fn board(&self) -> &'a str {
        self.boards.first().copied().unwrap_or("")
    }
}

/// How the value of a setting is found that counts. `None` if it is nothing.
type Find = fn(&Config, At<'_>) -> Option<Value>;

/// How to find the value of each setting, by its path in the table of the documentation.
///
/// It goes through what the rest of the program reads, so that it is the value that counts and
/// not only what is written.
const FIND: &[(&str, Find)] = &[
    ("default_board", |c, _| text(c.default_board.as_ref())),
    ("default_sprint_days", |c, _| number(c.sprint_days())),
    ("default_agent_kind", |c, _| {
        text(Some(default_agent_kind(c, None)))
    }),
    ("agent_args.<kind>", |c, at| {
        list(c.agent_args.get(at.name).into_iter().flatten())
    }),
    ("extra_agent_args.<kind>.easy", |c, at| {
        list(
            c.extra_agent_args
                .get(at.name)
                .iter()
                .flat_map(|it| &it.easy),
        )
    }),
    ("extra_agent_args.<kind>.medium", |c, at| {
        list(
            c.extra_agent_args
                .get(at.name)
                .iter()
                .flat_map(|it| &it.medium),
        )
    }),
    ("extra_agent_args.<kind>.hard", |c, at| {
        list(
            c.extra_agent_args
                .get(at.name)
                .iter()
                .flat_map(|it| &it.hard),
        )
    }),
    ("extra_agent_args.<kind>.review", |c, at| {
        list(
            c.extra_agent_args
                .get(at.name)
                .iter()
                .flat_map(|it| &it.review),
        )
    }),
    ("extra_agent_args.<kind>.finalize", |c, at| {
        list(
            c.extra_agent_args
                .get(at.name)
                .iter()
                .flat_map(|it| &it.finalize),
        )
    }),
    ("workspace_mode", |c, at| {
        text(Some(c.workspace_mode_for(at.board()).as_str()))
    }),
    ("agent_language", |c, _| {
        text(Some(c.agent_language().label()))
    }),
    ("start.prompt_template", |c, _| {
        text(c.start.prompt_template.as_ref())
    }),
    ("start.prompt_template_file", |c, _| {
        text(c.start.prompt_template_file.as_ref())
    }),
    ("worktree.base_branch", |c, at| {
        text(c.base_branch_for(at.board()))
    }),
    ("worktree.setup", |c, at| {
        text(c.setup_for(at.board()).command)
    }),
    ("worktree.setup_timeout_secs", |c, at| {
        number(c.setup_for(at.board()).timeout.as_secs())
    }),
    ("review.agent", |c, at| {
        text(Some(c.review_for(at.board()).agent))
    }),
    ("review.fallback_agent", |c, at| {
        text(c.review_for(at.board()).fallback_agent)
    }),
    ("review.auto", |c, at| truth(c.review_for(at.board()).auto)),
    ("review.max_rework", |c, at| {
        number(c.review_for(at.board()).max_rework)
    }),
    ("review.auto_done", |c, at| {
        truth(c.review_for(at.board()).auto_done)
    }),
    ("finalize.agent", |c, at| {
        text(c.finalize_for(at.board()).agent)
    }),
    ("finalize.merge_args", |c, at| {
        list(&c.finalize_for(at.board()).merge_args)
    }),
    ("finalize.prepare_ahead", |c, at| {
        truth(c.finalize_for(at.board()).prepare_ahead)
    }),
    ("finalize.base_branch", former_base_branch),
    ("agent_tests.max_mins", |c, _| {
        number(c.agent_test_max_mins())
    }),
    ("dod.items", |c, at| {
        Value::try_from(&c.dod_for(at.board()).items).ok()
    }),
    ("dod.enforce", |c, at| {
        text(Some(c.dod_for(at.board()).enforce.as_str()))
    }),
    ("dod.timeout_secs", |c, at| {
        number(c.dod_for(at.board()).timeout().as_secs())
    }),
    ("dod.max_running", |c, _| {
        c.max_running_checks().and_then(number)
    }),
    ("dor.require_acceptance", |c, at| {
        truth(c.dor_for(at.board()).require_acceptance)
    }),
    ("dor.require_points", |c, at| {
        truth(c.dor_for(at.board()).require_points)
    }),
    ("dor.require_description", |c, at| {
        truth(c.dor_for(at.board()).require_description)
    }),
    ("dor.require_dependencies_done", |c, at| {
        truth(c.dor_for(at.board()).require_dependencies_done)
    }),
    ("dor.max_points", |c, at| {
        c.dor_for(at.board()).max_points.and_then(number)
    }),
    ("dor.enforce", |c, at| {
        text(Some(c.dor_for(at.board()).enforce.as_str()))
    }),
    ("sprint.auto_close", |c, _| truth(c.sprint.auto_close)),
    ("sprint.forecast_sprints", |c, _| {
        number(c.sprint.forecast_sprints())
    }),
    ("sprint_planner.skills", |c, _| {
        Value::try_from(c.sprint_planner.skills).ok()
    }),
    ("sprint_planner.backend", |c, _| {
        let planner = &c.sprint_planner;
        let is_own = planner.command.is_some() || planner.args.is_some();
        let usual = (!is_own).then(PlannerBackend::default);
        Value::try_from(planner.backend.or(usual)?).ok()
    }),
    // With `backend`, these two have no effect.
    ("sprint_planner.command", |c, _| {
        let planner = &c.sprint_planner;
        text(
            planner
                .command
                .as_ref()
                .filter(|_| planner.backend.is_none()),
        )
    }),
    ("sprint_planner.args", |c, _| {
        let planner = &c.sprint_planner;
        list(
            planner
                .args
                .as_ref()
                .filter(|_| planner.backend.is_none())?,
        )
    }),
    ("sprint_planner.timeout_secs", |c, _| {
        number(c.sprint_planner.resolve().timeout().as_secs())
    }),
    ("sprint_review.tag", |c, _| truth(c.sprint_review.tag)),
    ("sprint_review.tag_prefix", |c, _| {
        text(Some(c.sprint_review.tag_prefix()))
    }),
    ("wip_limits.in_progress", |c, _| {
        c.wip_limits.in_progress_on(None).and_then(number)
    }),
    ("wip_limits.review", |c, _| {
        c.wip_limits.limit_for(Status::Review).and_then(number)
    }),
    ("wip_limits.machines.<name>", |c, at| {
        let limit = c.wip_limits.in_progress_on(Some(at.name.trim()));
        limit.and_then(number)
    }),
    ("machines.<name>.priority", |c, at| {
        number(c.machine(at.name.trim()).rank())
    }),
    ("machines.<name>.assign", |c, at| {
        truth(c.machine(at.name.trim()).assign)
    }),
    ("machines.<name>.max_difficulty", |c, at| {
        let limit = c.machine(at.name.trim()).max_difficulty;
        text(limit.map(Difficulty::as_str))
    }),
    ("machines.<name>.hand_over_after_mins", |c, at| {
        let limit = c.machine(at.name.trim()).hand_over_after_mins;
        limit.and_then(number)
    }),
    ("machines.<name>.alias", |c, at| {
        text(c.machine(at.name.trim()).alias)
    }),
    ("machines.<name>.color", |c, at| {
        text(c.machine(at.name.trim()).color)
    }),
    ("machines.<name>.may_change", |c, at| {
        truth(c.machine(at.name.trim()).may_change)
    }),
    ("facilitator.enabled", |c, at| {
        truth(c.facilitator_for(at.board()).enabled)
    }),
    ("facilitator.standup_at", |c, at| {
        let time = c.facilitator_for(at.board()).standup_at;
        let time = time.map(|time| time.strftime("%H:%M").to_string());
        text(Some(time.unwrap_or_else(|| "off".to_string())))
    }),
    ("facilitator.approval_after_mins", |c, at| {
        number(c.facilitator_for(at.board()).approval_after.as_mins())
    }),
    ("facilitator.impediment_after_hours", |c, at| {
        number(c.facilitator_for(at.board()).impediment_after.as_hours())
    }),
    ("facilitator.aging_after_hours", |c, at| {
        let time = c.facilitator_for(at.board()).aging_after;
        number(time.map_or(0, |time| time.as_hours()))
    }),
    ("facilitator.refine_below", |c, at| {
        number(c.facilitator_for(at.board()).refine_below)
    }),
    ("notifications.enabled", |c, _| {
        truth(c.notifications.enabled)
    }),
    ("notifications.command", |c, _| {
        text(c.notifications.command.as_ref())
    }),
    ("backup.dir", |c, _| text(c.backup.dir.as_ref())),
    ("backup.interval_hours", |c, _| {
        number(c.backup.interval_hours())
    }),
    ("backup.keep", |c, _| number(c.backup.keep())),
    ("ui.diff_command", |c, _| text(Some(c.ui.diff_command()))),
    ("ui.theme", |c, _| text(Some(c.ui.theme()))),
    ("ui.locale", |c, _| text(Some(c.ui.locale()))),
    ("ui.columns", |c, _| {
        let columns = c.ui.columns();
        // As the documentation writes them.
        list(columns.iter().map(|it| it.as_str().replace('_', "-")))
    }),
    ("ui.details", |c, _| truth(c.ui.details)),
    ("ui.animations", |c, _| truth(c.ui.animations_enabled())),
    ("ui.mouse", |c, _| truth(c.ui.mouse_enabled())),
    ("ui.refresh_secs", |c, _| {
        number(c.ui.refresh_interval().as_secs())
    }),
    ("keys.<action>", |c, at| {
        let (_, action) = KEY_NAMES.iter().find(|(name, _)| *name == at.name)?;
        let key = Keymap::from_config(&c.keys).get(*action);
        text((key != NO_KEY).then(|| key.to_string()))
    }),
];

fn text(text: Option<impl ToString>) -> Option<Value> {
    Some(Value::String(text?.to_string()))
}

fn truth(value: bool) -> Option<Value> {
    Some(Value::Boolean(value))
}

fn number(number: impl TryInto<i64>) -> Option<Value> {
    number.try_into().ok().map(Value::Integer)
}

fn list(texts: impl IntoIterator<Item = impl ToString>) -> Option<Value> {
    let texts = texts
        .into_iter()
        .map(|text| Value::String(text.to_string()));
    Some(Value::Array(texts.collect()))
}

/// What `[finalize] base_branch` adds: nothing where `[worktree]` has one as well. The sections
/// of a board come before those for all boards, see [`Config::base_branch_for`].
fn former_base_branch(config: &Config, at: At<'_>) -> Option<Value> {
    let board = config.boards.get(at.board());
    let board = board.map(|board| (&board.worktree.base_branch, &board.finalize.base_branch));
    let board = board.filter(|(newer, former)| newer.is_some() || former.is_some());
    let global = (&config.worktree.base_branch, &config.finalize.base_branch);
    match board.unwrap_or(global) {
        (None, Some(_)) => text(config.base_branch_for(at.board())),
        _ => None,
    }
}

/// Whether `[boards.<slug>]` can set what is at `path`.
fn is_per_board(path: &[&str]) -> bool {
    match path {
        ["workspace_mode"] => true,
        // That is about the computer.
        ["dod", "max_running"] => false,
        [section, _] => {
            matches!(
                *section,
                "worktree" | "review" | "finalize" | "facilitator" | "dod" | "dor"
            )
        }
        _ => false,
    }
}

fn is_placeholder(name: &str) -> bool {
    name.starts_with('<')
}

/// What is written at `path` below `table`.
fn written<'a>(table: &'a Table, path: &[&str]) -> Option<&'a Value> {
    let (name, sections) = path.split_last()?;
    let mut table = table;
    for section in sections {
        table = table.get(*section)?.as_table()?;
    }
    table.get(*name)
}

/// The name of a setting as people write it: `[review] auto_done`.
fn name_of(path: &[&str]) -> String {
    let (sections, name) = match path.split_last() {
        Some((name, sections)) if !is_slug_row(path) => (sections, Some(name)),
        _ => (path, None),
    };
    let key = |name: &&str| match is_placeholder(name) {
        true => name.to_string(),
        false => written_key(name),
    };
    let sections: Vec<String> = sections.iter().map(key).collect();
    let section = (!sections.is_empty()).then(|| format!("[{}]", sections.join(".")));
    let parts: Vec<String> = section.into_iter().chain(name.map(key)).collect();
    parts.join(" ")
}

/// Whether `path` is that of `[boards.<slug>]`, the only row that is a section.
fn is_slug_row(path: &[&str]) -> bool {
    path == ["boards", "<slug>"]
}

/// `name` as TOML wants it for a key.
fn written_key(name: &str) -> String {
    let is_bare = |it: char| it.is_ascii_alphanumeric() || matches!(it, '_' | '-');
    if !name.is_empty() && name.chars().all(is_bare) {
        return name.to_string();
    }
    Value::from(name).to_string()
}

/// The path that `[review] auto_done` or `review.auto_done` is about.
fn path_of(name: &str) -> Vec<&str> {
    let section = name.trim().strip_prefix('[');
    let (section, name) = match section.and_then(|rest| rest.split_once(']')) {
        Some((section, name)) => (Some(section), name.trim()),
        None => (None, name.trim()),
    };
    let parts = section
        .into_iter()
        .chain((!name.is_empty() || section.is_none()).then_some(name));
    parts
        .flat_map(|part| part.split('.'))
        .map(str::trim)
        .collect()
}

impl SettingsFile {
    /// Nothing is created if there is no file at `path`: every setting has its default then.
    pub fn read(path: &Path) -> Self {
        Self::of(Config::read_text(path), path)
    }

    /// The same for the text `raw` of the file.
    fn of(raw: Result<Option<String>, ConfigError>, path: &Path) -> Self {
        let exists = !matches!(raw, Ok(None));
        let read = raw.and_then(|raw| {
            let raw = raw.unwrap_or_default();
            Ok((Config::parse(&raw, path)?, raw))
        });
        let (config, written, problem) = match read {
            // `Config` has just been made of the same text, so it is no mistake here either.
            Ok((config, raw)) => (config, toml::from_str(&raw).unwrap_or_default(), None),
            Err(problem) => (Config::default(), Table::new(), Some(problem)),
        };
        Self {
            exists,
            problem,
            defaults: Config {
                default_agent_kind: config.default_agent_kind.clone(),
                ..Config::default()
            },
            config,
            written,
        }
    }

    /// The language of the board, which the descriptions are in, as `UiConfig::locale` gives it.
    pub fn locale(&self) -> &'static str {
        self.config.ui.locale()
    }

    /// The settings with their values for a board whose sections are under `boards`: its own
    /// slug, then the one it has on its Main Machine if it is joined, in the order in which they
    /// count. Empty for all boards. With `wanted`, only that section or setting.
    pub fn settings(
        &self,
        boards: &[&str],
        wanted: Option<&str>,
    ) -> Result<Vec<Setting>, UnknownSetting> {
        let rows = table::rows(self.locale());
        let config = self.merged(boards);
        match wanted {
            None => Ok(rows
                .iter()
                .map(|row| self.setting(&config, row, boards))
                .collect()),
            Some(name) => self.select(&config, &rows, boards, name),
        }
    }

    /// The settings with the sections of all the names of a board merged into the first one:
    /// what one sets wins over the next, and the rest comes from `config.toml` for all boards.
    fn merged<'a>(&'a self, boards: &[&str]) -> Cow<'a, Config> {
        let Some((first, rest)) = boards.split_first() else {
            return Cow::Borrowed(&self.config);
        };
        if rest.is_empty() {
            return Cow::Borrowed(&self.config);
        }
        let overrides = boards
            .iter()
            .rev()
            .filter_map(|slug| self.config.boards.get(*slug))
            .fold(BoardOverrides::default(), |base, own| own.over(&base));
        let mut config = self.config.clone();
        config.boards.insert((*first).to_string(), overrides);
        Cow::Owned(config)
    }

    /// The setting of `row`, with all that is set for it if the human chooses a name in it.
    fn setting(&self, config: &Config, row: &Row, boards: &[&str]) -> Setting {
        let has_name = row.path.iter().any(|name| is_placeholder(name));
        let entries = match (is_slug_row(&row.path), has_name) {
            (true, _) => self.overrides(),
            (false, true) => self.entries(&row.path),
            (false, false) => Vec::new(),
        };
        let now = if has_name {
            Now::default()
        } else {
            self.now(config, &row.path, At { boards, name: "" })
        };
        Setting {
            entries,
            ..described(row, &row.path, self.default(&row.path, ""), now)
        }
    }

    /// The names at the place of the placeholder in `path`, as the file has them. For a key of
    /// the board, every action is one.
    fn names(&self, path: &[&str]) -> BTreeSet<String> {
        let place = path.iter().position(|name| is_placeholder(name));
        let section = place.and_then(|place| written(&self.written, &path[..place]));
        let names = section.and_then(Value::as_table).into_iter().flatten();
        let mut names: BTreeSet<String> = names.map(|(name, _)| name.clone()).collect();
        if path[0] == "keys" {
            names.extend(KEY_NAMES.iter().map(|(name, _)| name.to_string()));
        }
        names
    }

    /// What is set for each name that the human has chosen at the placeholder in `path`, and for
    /// each key of the board what it is.
    fn entries(&self, path: &[&str]) -> Vec<Entry> {
        let names = self.names(path);
        let entry = |name: &String| {
            let own = with_name(path, name);
            let is_set = written(&self.written, &own).is_some();
            (is_set || path[0] == "keys").then(|| Entry {
                name: name_of(&own),
                now: self.now(&self.config, path, At { boards: &[], name }),
                default: self.default(path, name),
            })
        };
        names.iter().filter_map(entry).collect()
    }

    /// Everything that is set for single boards.
    fn overrides(&self) -> Vec<Entry> {
        let boards = self.names(&["boards", "<slug>"]);
        let entries = boards.iter().flat_map(|slug| {
            let paths = self.paths_of(slug);
            paths.into_iter().map(|path| {
                let path: Vec<&str> = path.iter().map(String::as_str).collect();
                self.overridden(slug, &path)
            })
        });
        entries.collect()
    }

    /// The setting at `path` as the board `slug` has it.
    fn overridden(&self, slug: &str, path: &[&str]) -> Entry {
        let own: Vec<&str> = ["boards", slug].iter().chain(path).copied().collect();
        let boards = [slug];
        let now = match is_per_board(path) {
            true => self.now(
                &self.config,
                path,
                At {
                    boards: &boards,
                    name: "",
                },
            ),
            // It has no effect there.
            false => Now {
                value: None,
                source: Some(Source::Board(slug.to_string())),
                written: written(&self.written, &own).cloned(),
            },
        };
        Entry {
            name: name_of(&own),
            now,
            default: self.default(path, ""),
        }
    }

    /// The path of each setting that the file has for the board `slug`.
    fn paths_of(&self, slug: &str) -> Vec<Vec<String>> {
        let own = written(&self.written, &["boards", slug]);
        let own = own.and_then(Value::as_table).into_iter().flatten();
        let paths = own.flat_map(|(name, value)| match value {
            Value::Table(section) => {
                let path = |key: &String| vec![name.clone(), key.clone()];
                section.keys().map(path).collect()
            }
            _ => vec![vec![name.clone()]],
        });
        paths.collect()
    }

    /// What counts at `path` if nothing is written there.
    fn default(&self, path: &[&str], name: &str) -> Option<Value> {
        let defaults = match path {
            ["default_agent_kind"] => &Config::default(),
            _ => &self.defaults,
        };
        find(defaults, path, At { boards: &[], name })
    }

    /// What the setting at `path` is now.
    fn now(&self, config: &Config, path: &[&str], at: At<'_>) -> Now {
        if self.problem.is_some() {
            return Now::default();
        }
        let value = find(config, path, at);
        let (source, written) = match origin(&self.written, &with_name(path, at.name), at.boards) {
            Some((source, written)) => (source, Some(written)),
            None => (Source::Default, None),
        };
        let written = written.filter(|written| Some(*written) != value.as_ref());
        Now {
            written: written.cloned(),
            source: Some(source),
            value,
        }
    }

    /// What `name` is about: a setting, or all of a section.
    fn select(
        &self,
        config: &Config,
        rows: &[Row],
        boards: &[&str],
        name: &str,
    ) -> Result<Vec<Setting>, UnknownSetting> {
        let wanted = path_of(name);
        let begins = |path: &[&str]| path.len() >= wanted.len() && path[..wanted.len()] == wanted;
        let found: Vec<&Row> = rows.iter().filter(|row| begins(&row.path)).collect();
        if !found.is_empty() {
            return Ok(found
                .into_iter()
                .map(|row| self.setting(config, row, boards))
                .collect());
        }

        // With a name that the human has chosen in it.
        let fits = |row: &&Row| {
            let mut names = row.path.iter().zip(&wanted);
            let is_long_enough = row.path.len() >= wanted.len() || is_slug_row(&row.path);
            is_long_enough && names.all(|(own, wanted)| is_placeholder(own) || own == wanted)
        };
        let fitting: Vec<&Row> = rows.iter().filter(fits).collect();
        if fitting.is_empty() {
            let is_similar = |row: &&Row| row.path.last() == wanted.last();
            let similar = rows.iter().filter(is_similar).map(|row| row.path.join("."));
            return Err(UnknownSetting::NoSuchName {
                name: name.to_string(),
                similar: similar.collect(),
            });
        }
        if self.problem.is_some() {
            return Ok(fitting
                .into_iter()
                .map(|row| self.setting(config, row, boards))
                .collect());
        }
        let found: Vec<Setting> = match wanted[..] {
            ["boards", slug, ref rest @ ..] => self.select_overrides(rows, slug, rest),
            _ => {
                let named = fitting.iter().filter_map(|row| self.named(row, &wanted));
                named.collect()
            }
        };
        if found.is_empty() {
            return Err(UnknownSetting::NotSet {
                name: name.to_string(),
                section: section_of(fitting[0]),
            });
        }
        Ok(found)
    }

    /// The setting of `row` under the name that `wanted` has for it. `None` if the file has
    /// nothing under that name.
    fn named(&self, row: &Row, wanted: &[&str]) -> Option<Setting> {
        let place = row.path.iter().position(|name| is_placeholder(name))?;
        let name = wanted.get(place)?;
        let names = self.names(&row.path);
        let name = names.iter().find(|known| known.trim() == *name)?;
        let default = self.default(&row.path, name);
        let now = self.now(&self.config, &row.path, At { boards: &[], name });
        Some(described(row, &with_name(&row.path, name), default, now))
    }

    /// What the board `slug` sets itself, in the section or for the setting `rest` if that is
    /// not empty.
    fn select_overrides(&self, rows: &[Row], slug: &str, rest: &[&str]) -> Vec<Setting> {
        let paths = self.paths_of(slug);
        let settings = paths.iter().filter_map(|path| {
            let path: Vec<&str> = path.iter().map(String::as_str).collect();
            let row = rows.iter().find(|row| row.path == path)?;
            let Entry { name, now, default } = self.overridden(slug, &path);
            path.starts_with(rest).then(|| Setting {
                name,
                ..described(row, &path, default, now)
            })
        });
        settings.collect()
    }
}

fn described(row: &Row, path: &[&str], default: Option<Value>, now: Now) -> Setting {
    Setting {
        name: name_of(path),
        now,
        default,
        default_text: table::plain(row.default),
        values: table::plain(row.values),
        description: row.purpose.to_string(),
        entries: Vec::new(),
    }
}

/// The sections in front of the name that the human chooses in `row`.
fn section_of(row: &Row) -> String {
    let fixed = row.path.iter().take_while(|name| !is_placeholder(name));
    let fixed: Vec<&str> = fixed.copied().collect();
    fixed.join(".")
}

/// `path` with `name` in the place of the placeholder.
fn with_name<'a>(path: &[&'a str], name: &'a str) -> Vec<&'a str> {
    let own = path.iter().map(|it| match is_placeholder(it) {
        true => name,
        false => it,
    });
    own.collect()
}

fn find(config: &Config, path: &[&str], at: At<'_>) -> Option<Value> {
    let path = path.join(".");
    let (_, find) = FIND.iter().find(|(known, _)| *known == path)?;
    find(config, at)
}

/// Where the setting at `path` is written that counts for a board with the slugs `boards`, in
/// their order, and what that says. `None` if the default counts.
fn origin<'a>(file: &'a Table, path: &[&str], boards: &[&str]) -> Option<(Source, &'a Value)> {
    // Each place can have the Base Branch under its former name too.
    let any_of = |table: &'a Table| {
        let former = (path == ["worktree", "base_branch"])
            .then(|| written(table, &["finalize", "base_branch"]));
        written(table, path).or(former.flatten())
    };
    if is_per_board(path) {
        let sections = file.get("boards").and_then(Value::as_table);
        for slug in boards {
            let board = sections.and_then(|boards| boards.get(*slug)?.as_table());
            let Some(board) = board else {
                continue;
            };
            if let Some(value) = any_of(board) {
                return Some((Source::Board((*slug).to_string()), value));
            }
            // These take the place of the whole section.
            if matches!(path[0], "dod" | "dor") && board.contains_key(path[0]) {
                return None;
            }
        }
    }
    any_of(file).map(|value| (Source::File, value))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A name that no section has.
    const NO_SUCH: &str = "no-such";

    fn file(text: &str) -> SettingsFile {
        SettingsFile::of(Ok(Some(text.to_string())), Path::new("config.toml"))
    }

    /// `text` in TOML.
    fn toml(text: &str) -> Option<Value> {
        let table: Table = toml::from_str(&format!("it = {text}")).ok()?;
        table.get("it").cloned()
    }

    /// The only setting that `name` is about.
    fn only(file: &SettingsFile, board: Option<&str>, name: &str) -> Setting {
        only_of(file, board.as_slice(), name)
    }

    /// The only setting that `name` is about, for a board whose sections are under `boards`.
    fn only_of(file: &SettingsFile, boards: &[&str], name: &str) -> Setting {
        let mut found = file.settings(boards, Some(name)).expect(name);
        assert_eq!(found.len(), 1, "{name}: {found:?}");
        found.remove(0)
    }

    fn now(file: &SettingsFile, board: Option<&str>, name: &str) -> (Option<Value>, String) {
        let now = only(file, board, name).now;
        (now.value, now.source.expect("a source").as_text())
    }

    fn now_of(file: &SettingsFile, boards: &[&str], name: &str) -> (Option<Value>, String) {
        let now = only_of(file, boards, name).now;
        (now.value, now.source.expect("a source").as_text())
    }

    /// The names that `Config` knows in `section`, from what it says about one that it does not
    /// know. `None` if `section` is no section, or takes any name.
    fn known_names(section: &[&str]) -> Option<Vec<String>> {
        let heading = match section {
            [] => String::new(),
            _ => format!("[{}]\n", section.join(".")),
        };
        let error = toml::from_str::<Config>(&format!("{heading}{NO_SUCH} = 0")).err()?;
        let known = error.message().strip_prefix("unknown field `")?;
        let (_, known) = known.split_once("expected ")?;
        let known = known.split('`').skip(1).step_by(2);
        Some(known.map(str::to_string).collect())
    }

    /// The paths of all settings that `Config` knows at `path` and below, with `<>` for a name
    /// that the human chooses.
    fn known_settings(path: &[&str]) -> BTreeSet<String> {
        let below = |name: &str| known_settings(&[path, &[name]].concat());
        if let Some(names) = known_names(path) {
            return names.iter().flat_map(|name| below(name)).collect();
        }
        if known_names(&[path, &[NO_SUCH]].concat()).is_some() {
            return below(NO_SUCH);
        }
        let takes_any_name = ["0", "\"x\"", "[\"x\"]"].iter().any(|value| {
            let text = format!("[{}]\n{NO_SUCH} = {value}", path.join("."));
            toml::from_str::<Config>(&text).is_ok()
        });
        let name = path.join(".").replace(NO_SUCH, "<>");
        BTreeSet::from([if takes_any_name {
            format!("{name}.<>")
        } else {
            name
        }])
    }

    fn with_short_placeholders(path: &str) -> String {
        let names = path.split('.');
        let names = names.map(|name| if is_placeholder(name) { "<>" } else { name });
        names.collect::<Vec<_>>().join(".")
    }

    /// Whoever adds a setting adds a row to the table in `docs/configuration.md`, one to its
    /// translation, and how to find the value to `FIND`.
    #[test]
    fn every_setting_that_the_config_knows_is_listed() {
        let mut known = known_settings(&[]);
        let of_boards: BTreeSet<String> = known
            .iter()
            .filter_map(|path| path.strip_prefix("boards.<>.").map(str::to_string))
            .collect();
        assert!(!of_boards.is_empty());
        known.retain(|path| !path.starts_with("boards."));
        for path in ["default_board", "dod.items", "keys.<>", "machines.<>.alias"] {
            assert!(known.contains(path), "{path} is not in {known:?}");
        }

        let found: Vec<String> = FIND
            .iter()
            .map(|(path, _)| with_short_placeholders(path))
            .collect();
        assert_eq!(BTreeSet::from_iter(found.clone()), known, "FIND");
        assert_eq!(found.len(), known.len(), "FIND has one twice");

        // What a board can have is described once, and has to be said where that is.
        let per_board = |path: &&String| {
            let path: Vec<&str> = path.split('.').collect();
            is_per_board(&path) || path == ["dod", "max_running"]
        };
        let listed: BTreeSet<String> = found.iter().filter(per_board).cloned().collect();
        assert_eq!(listed, of_boards, "[boards.<slug>]");

        known.insert("boards.<>".to_string());
        for locale in ["en", "zh"] {
            let rows = table::rows(locale);
            let paths = rows.iter().map(|row| row.path.join("."));
            let paths: Vec<String> = paths.map(|path| with_short_placeholders(&path)).collect();
            assert_eq!(BTreeSet::from_iter(paths.clone()), known, "{locale}");
            assert_eq!(paths.len(), known.len(), "{locale} has one twice");
        }
    }

    /// The path of `row`, with a name that there can be where the human chooses one, and the
    /// config file that sets it to `value`.
    fn set(row: &Row, value: &str) -> (String, SettingsFile) {
        let name = if row.path[0] == "keys" {
            "edit"
        } else {
            "mini"
        };
        let path = with_name(&row.path, name);
        let (key, sections) = path.split_last().expect("a name");
        let text = match sections {
            [] => format!("{key} = {value}"),
            _ => format!("[{}]\n{key} = {value}", sections.join(".")),
        };
        (path.join("."), file(&text))
    }

    /// Whether `value` counts for the setting of `row` as it is written.
    fn counts(row: &Row, value: &str) -> bool {
        let (path, file) = set(row, value);
        if file.problem.is_some() {
            return false;
        }
        let now = only(&file, None, &path).now;
        now.written.is_none() && now.value == toml(value) && now.source == Some(Source::File)
    }

    /// What is between backticks in `cell` and is a value in TOML.
    fn values_in(cell: &'static str) -> impl Iterator<Item = &'static str> {
        let code = cell.split('`').skip(1).step_by(2);
        code.filter(|code| toml(code).is_some())
    }

    #[test]
    fn what_the_documentation_says_can_be_written_counts() {
        for locale in ["en", "zh"] {
            let rows = table::rows(locale);
            let mut ranges = 0;
            for row in rows.iter().filter(|row| !is_slug_row(&row.path)) {
                for value in values_in(row.values) {
                    assert!(counts(row, value), "{value} for {row:?}");
                }
                let range = [" to ", " 到 "]
                    .iter()
                    .find_map(|to| row.values.split_once(to));
                let (least, most) = match range {
                    Some((least, most)) => (least, Some(most)),
                    None => match [" or more", " 或更大"]
                        .iter()
                        .find_map(|more| row.values.strip_suffix(more))
                    {
                        Some(least) => (least, None),
                        None => continue,
                    },
                };
                ranges += 1;
                let least: i64 = least.parse().expect(row.values);
                assert!(counts(row, &least.to_string()), "{least} for {row:?}");
                assert!(!counts(row, &(least - 1).to_string()), "below {row:?}");
                if let Some(most) = most {
                    let most: i64 = most.parse().expect(row.values);
                    assert!(counts(row, &most.to_string()), "{most} for {row:?}");
                    assert!(!counts(row, &(most + 1).to_string()), "above {row:?}");
                }
            }
            assert!(ranges >= 20, "{locale}: only {ranges} ranges");
        }
    }

    #[test]
    fn the_documentation_has_the_default_that_counts() {
        let file = file("");
        for locale in ["en", "zh"] {
            for row in table::rows(locale) {
                let default = values_in(row.default).next().and_then(toml);
                let counts = match row.path[..] {
                    // In words, because it depends on another setting.
                    ["review", "agent"] => None,
                    _ => file.default(&row.path, ""),
                };
                assert_eq!(default, counts, "{row:?}");
            }
        }
    }

    #[test]
    fn a_value_is_the_default_or_that_for_all_boards_or_for_one() {
        let file = file(
            "[review]\nmax_rework = 5\nauto = true\n\
             [boards.demo.review]\nmax_rework = 1\n[boards.other]\nworkspace_mode = \"worktree\"",
        );
        let demo = Some("demo");
        let number = |number: i64| Some(Value::Integer(number));
        for (board, name, value, source) in [
            (None, "review.auto_done", truth(false), "default"),
            (demo, "review.auto_done", truth(false), "default"),
            (None, "review.auto", truth(true), "config.toml"),
            (demo, "review.auto", truth(true), "config.toml"),
            (None, "review.max_rework", number(5), "config.toml"),
            (demo, "review.max_rework", number(1), "[boards.demo]"),
            (Some("third"), "review.max_rework", number(5), "config.toml"),
            (demo, "workspace_mode", text(Some("shared")), "default"),
        ] {
            let found = now(&file, board, name);
            assert_eq!(found, (value, source.to_string()), "{name} for {board:?}");
        }
        let of_boards = only(&file, None, "boards").entries;
        let names: Vec<&str> = of_boards.iter().map(|it| it.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "[boards.demo.review] max_rework",
                "[boards.other] workspace_mode"
            ]
        );
    }

    /// A board of another Machine has its own slug here and the one it has there. Its own slug
    /// comes first, and each field takes the first one that sets it, as for its items.
    #[test]
    fn a_board_of_another_machine_has_both_names() {
        let file = file(
            "[review]\nmax_rework = 5\nauto = true\n\
             [boards.demo.review]\nmax_rework = 7\nagent = \"codex\"\n\
             [boards.demo-2.review]\nmax_rework = 1\n\
             [boards.demo.worktree]\nsetup = \"of host\"\nsetup_timeout_secs = 33\n\
             [boards.demo-2.worktree]\nsetup = \"of local\"",
        );
        let names = ["demo-2", "demo"];
        let number = |number: i64| Some(Value::Integer(number));
        for (name, value, source) in [
            ("review.max_rework", number(1), "[boards.demo-2]"),
            ("review.agent", text(Some("codex")), "[boards.demo]"),
            ("review.auto", truth(true), "config.toml"),
            ("worktree.setup", text(Some("of local")), "[boards.demo-2]"),
            ("worktree.setup_timeout_secs", number(33), "[boards.demo]"),
        ] {
            assert_eq!(
                now_of(&file, &names, name),
                (value, source.to_string()),
                "{name}"
            );
        }
        // Alone, each name is the board's own slug and nothing more.
        assert_eq!(
            now(&file, Some("demo-2"), "review.agent"),
            (text(Some("claude")), "default".into())
        );
        assert_eq!(
            now(&file, Some("demo"), "review.max_rework"),
            (number(7), "[boards.demo]".into())
        );
    }

    /// A section under the name of another Machine on the Base Branch counts like one under
    /// the board's own name, and a whole `dod` section replaces the one for all boards.
    #[test]
    fn the_other_name_carries_every_per_board_setting() {
        let settings = file(
            "[dod]\ntimeout_secs = 5\n\
             [boards.demo.dod]\ntimeout_secs = 7\n\
             [boards.demo.finalize]\nbase_branch = \"from-host\"\n\
             [boards.demo-2.worktree]\nbase_branch = \"from-local\"",
        );
        let names = ["demo-2", "demo"];
        let number = |number: i64| Some(Value::Integer(number));
        assert_eq!(
            now_of(&settings, &names, "worktree.base_branch"),
            (text(Some("from-local")), "[boards.demo-2]".into())
        );
        assert_eq!(
            now_of(&settings, &names, "finalize.base_branch"),
            (None, "[boards.demo]".into())
        );
        assert_eq!(
            now(&settings, Some("demo-2"), "worktree.setup"),
            (None, "default".into())
        );

        let only_local = file(
            "[dod]\ntimeout_secs = 5\n[boards.demo.dod]\ntimeout_secs = 7\n\
             [boards.demo-2.dod]\nenforce = \"block\"",
        );
        assert_eq!(
            now_of(&only_local, &names, "dod.enforce"),
            (text(Some("block")), "[boards.demo-2]".into())
        );
        assert_eq!(
            now_of(&only_local, &names, "dod.timeout_secs"),
            (number(600), "default".into())
        );
        assert_eq!(
            now(&only_local, Some("demo"), "dod.timeout_secs"),
            (number(7), "[boards.demo]".into())
        );
    }

    /// A board that has one of these sections gets nothing from the one for all boards.
    #[test]
    fn a_definition_of_a_board_replaces_the_one_for_all() {
        let file = file(
            "[dod]\nenforce = \"block\"\ntimeout_secs = 5\nmax_running = 2\n\
             [boards.demo.dod]\ntimeout_secs = 7\nmax_running = 1",
        );
        let demo = Some("demo");
        let source = |name: &str| now(&file, demo, name);
        assert_eq!(
            source("dod.timeout_secs"),
            (number(7), "[boards.demo]".into())
        );
        assert_eq!(
            source("dod.enforce"),
            (text(Some("warn")), "default".into())
        );
        // That is about the computer.
        assert_eq!(source("dod.max_running"), (number(2), "config.toml".into()));
        let of_board = only(&file, None, "boards.demo.dod.max_running").now;
        assert_eq!((of_board.value, of_board.written), (None, number(1)));
    }

    /// Something else counts than what is written.
    #[test]
    fn what_has_no_effect_as_it_is_written_is_shown_too() {
        let demo = Some("demo");
        for (text, board, name, value) in [
            ("[ui]\nrefresh_secs = 1000", None, "ui.refresh_secs", "300"),
            ("[ui]\ntheme = \"nope\"", None, "ui.theme", "\"default\""),
            (
                "workspace_mode = \"git_worktree\"",
                None,
                "workspace_mode",
                "\"worktree\"",
            ),
            ("[keys]\nedit = \"q\"", None, "keys.edit", "\"e\""),
            ("[keys]\nnothing = \"x\"", None, "keys.nothing", ""),
            (
                "[sprint_planner]\nbackend = \"pi\"\ncommand = \"mine\"",
                None,
                "sprint_planner.command",
                "",
            ),
            (
                "[finalize]\nagent = \"claude\"\n[boards.demo.finalize]\nagent = \"\"",
                demo,
                "finalize.agent",
                "",
            ),
        ] {
            let now = only(&file(text), board, name).now;
            assert_eq!(now.value, toml(value), "{text}");
            let written = text.rsplit_once(" = ").expect("a value").1;
            assert_eq!(now.written, toml(written), "{text}");
        }
    }

    #[test]
    fn the_base_branch_can_still_be_under_its_former_name() {
        let name = "worktree.base_branch";
        let former = "finalize.base_branch";
        let both = file(
            "[worktree]\nbase_branch = \"new\"\n[finalize]\nbase_branch = \"old\"\n\
             [boards.demo.finalize]\nbase_branch = \"own\"",
        );
        let demo = Some("demo");
        let branch = |name: &str| text(Some(name));
        assert_eq!(
            now(&both, None, name),
            (branch("new"), "config.toml".into())
        );
        assert_eq!(now(&both, None, former), (None, "config.toml".into()));
        assert_eq!(
            now(&both, demo, name),
            (branch("own"), "[boards.demo]".into())
        );
        assert_eq!(
            now(&both, demo, former),
            (branch("own"), "[boards.demo]".into())
        );
        let old = file("[finalize]\nbase_branch = \"old\"");
        assert_eq!(now(&old, None, name), (branch("old"), "config.toml".into()));
        assert_eq!(
            now(&old, None, former),
            (branch("old"), "config.toml".into())
        );
    }

    #[test]
    fn the_reviewer_is_the_default_agent_unless_there_is_another() {
        let file = file("default_agent_kind = \"codex\"");
        let agent = only(&file, None, "review.agent");
        assert_eq!(agent.now.value, text(Some("codex")));
        assert_eq!(agent.now.source, Some(Source::Default));
        assert_eq!(agent.default, text(Some("codex")));
        let kind = only(&file, None, "default_agent_kind");
        assert_eq!(kind.default, text(Some("claude")));
    }

    #[test]
    fn a_name_selects_a_setting_or_a_section() {
        let file = file(
            "[machines.mini]\nalias = \"Mac mini\"\n[machines.vps]\nassign = false\n\
             [boards.demo.review]\nauto = true\n[agent_args]\n\"my agent\" = [\"-x\"]",
        );
        let names = |wanted: &str| -> Vec<String> {
            let found = file.settings(&[], Some(wanted)).expect(wanted);
            found.into_iter().map(|setting| setting.name).collect()
        };
        for wanted in ["review.auto", "[review] auto", " review.auto "] {
            assert_eq!(names(wanted), ["[review] auto"], "{wanted}");
        }
        assert_eq!(
            names("[sprint]"),
            ["[sprint] auto_close", "[sprint] forecast_sprints"]
        );
        assert_eq!(names("wip_limits").len(), 3, "with the section in it");
        assert_eq!(names("default_board"), ["default_board"]);
        let of_all = names("machines");
        assert!(of_all.contains(&"[machines.<name>] alias".to_string()));
        assert_eq!(names("machines.mini").len(), of_all.len());
        assert_eq!(names("machines.mini.alias"), ["[machines.mini] alias"]);
        assert_eq!(names("keys.edit"), ["[keys] edit"]);
        assert_eq!(names("agent_args.my agent"), ["[agent_args] \"my agent\""]);
        assert_eq!(names("boards.demo"), ["[boards.demo.review] auto"]);
        assert_eq!(names("boards.demo.review"), ["[boards.demo.review] auto"]);

        let set: Vec<String> = file
            .settings(&[], Some("machines"))
            .expect("machines")
            .into_iter()
            .flat_map(|setting| setting.entries)
            .map(|entry| entry.name)
            .collect();
        assert_eq!(set, ["[machines.vps] assign", "[machines.mini] alias"]);
    }

    #[test]
    fn a_name_that_is_no_setting_says_where_to_look() {
        let file = file("[boards.demo.review]\nauto = true");
        let refusal = |wanted: &str| {
            let refused = file.settings(&[], Some(wanted)).expect_err(wanted);
            refused.to_string()
        };
        for (wanted, says) in [
            (
                "theme",
                "there is no setting or section `theme`; did you mean `ui.theme`?",
            ),
            (
                "review.nothing",
                "there is no setting or section `review.nothing`; `herdr-scrum config list` has \
                 them all",
            ),
            (
                "machines.mini",
                "config.toml sets nothing for `machines.mini`; `herdr-scrum config list machines` \
                 has what can be set there",
            ),
        ] {
            assert_eq!(refusal(wanted), says);
        }
        for wanted in [
            "",
            "machines.mini.nothing",
            "default_board.x",
            "review.auto.x",
        ] {
            assert!(
                refusal(wanted).starts_with("there is no setting"),
                "{wanted:?}"
            );
        }
        for wanted in [
            "boards.other",
            "boards.demo.dod",
            "boards.demo.review.agent",
        ] {
            assert!(
                refusal(wanted).starts_with("config.toml sets nothing"),
                "{wanted}"
            );
        }
    }

    #[test]
    fn without_the_file_only_the_defaults_are_known() {
        let file = file("[review]\nauto = true\nautoo = true\n[machines.mini]\nassign = false");
        assert_eq!(file.problem.as_ref().and_then(ConfigError::line), Some(3));
        let all = file.settings(&["demo"], None).expect("all");
        assert_eq!(all.len(), table::rows("en").len());
        for setting in &all {
            assert_eq!(setting.now, Now::default(), "{}", setting.name);
        }
        let auto = only(&file, None, "review.auto");
        assert_eq!(auto.default, truth(false));
        // Nobody can say whether there is a machine with this name.
        let of_machine = file.settings(&[], Some("machines.mini.alias"));
        assert_eq!(
            of_machine.expect("a setting")[0].name,
            "[machines.<name>] alias"
        );
        let keys = only(&file, None, "keys").entries;
        let edit = keys.iter().find(|key| key.name == "[keys] edit");
        assert_eq!(edit.expect("edit").default, text(Some("e")));
    }

    /// `config list` shows every value. Something secret would need another way: that it is set,
    /// and not what it is.
    #[test]
    fn no_setting_is_a_secret() {
        for (path, _) in FIND {
            for word in ["token", "secret", "password", "credential", "api_key"] {
                assert!(!path.contains(word), "{path}");
            }
        }
    }
}
