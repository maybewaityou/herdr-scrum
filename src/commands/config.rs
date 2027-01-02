//! `config`: every setting with its value, and the template of `config.toml`. Nothing is changed.

use anyhow::{Context, anyhow};
use serde::Serialize;
use toml::Value;
use unicode_width::UnicodeWidthStr;

use super::context::board_named;
use crate::cli::{ConfigArgs, ConfigCommand, ConfigListArgs};
use crate::config::plugin_config_dir;
use crate::service::settings::{Now, Setting, SettingsFile, Source};
use crate::service::{CONFIG_TEMPLATE, received};
use crate::store::Store;
use crate::tui::ui::{fill, hanging_text, set_locale, tr};

/// What fits into a usual terminal.
const WIDTH: usize = 80;

pub fn run(args: ConfigArgs, board: Option<&str>) -> anyhow::Result<()> {
    match args.command {
        ConfigCommand::List(args) => list(&args, board),
        ConfigCommand::Template => {
            print!("{CONFIG_TEMPLATE}");
            Ok(())
        }
    }
}

/// What `--json` prints.
#[derive(Serialize)]
struct Listed {
    config: String,
    exists: bool,
    board: Option<String>,
    error: Option<Problem>,
    settings: Vec<Setting>,
}

#[derive(Serialize)]
struct Problem {
    line: Option<usize>,
    message: String,
}

fn list(args: &ConfigListArgs, board: Option<&str>) -> anyhow::Result<()> {
    let path = plugin_config_dir().join("config.toml");
    let file = SettingsFile::read(&path);
    // Without the values for all boards, those for one are not known either.
    let board = board.filter(|_| file.problem.is_none());
    let names = board.map(names_of).transpose()?;
    let slugs: Vec<&str> = names
        .as_deref()
        .unwrap_or_default()
        .iter()
        .map(String::as_str)
        .collect();
    let board = names.as_ref().and_then(|names| names.first());
    let settings = file.settings(&slugs, args.name.as_deref())?;
    let path = path.display().to_string();
    if args.json {
        let listed = Listed {
            config: path,
            exists: file.exists,
            board: board.cloned(),
            error: file.problem.as_ref().map(|problem| Problem {
                line: problem.line(),
                message: problem.reason(),
            }),
            settings,
        };
        println!("{}", serde_json::to_string_pretty(&listed)?);
    } else {
        set_locale(file.locale());
        println!("{path}");
        print_wrapped("", &heading(&file, board.map(String::as_str)));
        for setting in &settings {
            println!();
            print_setting(setting, file.problem.is_none());
        }
    }
    match file.problem {
        // Its text has the source already.
        Some(problem) => Err(anyhow!("{problem}")),
        None => Ok(()),
    }
}

/// The names of the board that `--board` names: its slug on this computer, then the one it has
/// on its Main Machine if it is joined, in the order in which their sections count. Only this
/// needs the database.
fn names_of(board: &str) -> anyhow::Result<Vec<String>> {
    let store = Store::open_default_for_reading().context("open scrum database")?;
    let board = board_named(&store, board)?;
    Ok(received::board_names(&store, &board)?)
}

/// What the values below are, under the path of the file.
fn heading(file: &SettingsFile, board: Option<&str>) -> String {
    if let Some(problem) = &file.problem {
        let reason = problem.reason();
        return match problem.line() {
            Some(line) => fill(
                "There is a mistake in line {}, so only the defaults are known: {}",
                &[line.to_string(), reason],
            ),
            None => fill(
                "This file cannot be read, so only the defaults are known: {}",
                &[reason],
            ),
        };
    }
    match board {
        _ if !file.exists => tr("There is no such file, so every setting has its default.").into(),
        Some(board) => fill("The settings as they are for the board {}.", &[board]),
        None => tr("The settings as they are for all boards.").into(),
    }
}

/// With `is_known`, also what the setting is now.
fn print_setting(setting: &Setting, is_known: bool) {
    println!("{}", setting.name);
    print_wrapped("  ", &setting.description);
    let values = fill("Values: {}", &[&setting.values]);
    let default = fill("Default: {}", &[&setting.default_text]);
    let both = format!("  {values} · {default}");
    if both.width() <= WIDTH {
        println!("{both}");
    } else {
        print_wrapped("  ", &values);
        print_wrapped("  ", &default);
    }
    if setting.now.source.is_some() {
        let before = fill("  Now: {}", &[""]);
        println!("{before}{}", shown(&setting.now, &before));
    } else if is_known && setting.entries.is_empty() {
        println!("{}", fill("  Now: {}", &[tr("none")]));
    } else if is_known {
        println!("{}", fill("  Now: {}", &[""]).trim_end());
    }
    for entry in &setting.entries {
        let before = format!("    {} = ", entry.name);
        let default = Now {
            value: entry.default.clone(),
            ..Now::default()
        };
        let now = if is_known { &entry.now } else { &default };
        println!("{before}{}", shown(now, &before));
    }
}

fn print_wrapped(before: &str, text: &str) {
    for line in hanging_text(before, before, text, WIDTH) {
        println!("{line}");
    }
}

/// The value behind `before`, and where it is from. What is in the file stays as it is, however
/// long it is, so that it can be copied.
fn shown(now: &Now, before: &str) -> String {
    let source = match &now.source {
        Some(Source::Default) | None => tr("default").to_string(),
        Some(source) => source.as_text(),
    };
    let indent = before.len() - before.trim_start().len();
    let room = WIDTH.saturating_sub(before.width() + format!(" ({source})").width());
    let in_toml = |value: &Value| in_toml(value, room, indent);
    let value = match &now.value {
        Some(value) => in_toml(value),
        None => tr("none").to_string(),
    };
    match &now.written {
        Some(written) => {
            let written = fill("written there: {}", &[in_toml(written)]);
            format!("{value} ({source}; {written})")
        }
        None => format!("{value} ({source})"),
    }
}

/// `value` as it can stand in `config.toml`. A list that takes more than `room` columns has a
/// line for each of its values.
fn in_toml(value: &Value, room: usize, indent: usize) -> String {
    let text = value.to_string();
    let Value::Array(values) = value else {
        return text;
    };
    if values.is_empty() || text.width() <= room {
        return text;
    }
    let blanks = " ".repeat(indent);
    let values = values.iter().map(|value| format!("{blanks}  {value},\n"));
    format!("[\n{}{blanks}]", values.collect::<String>())
}
