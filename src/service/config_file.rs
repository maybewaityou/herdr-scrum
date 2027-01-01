//! The human edits the settings of this computer, which are in `config.toml`.

use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::Path;

use anyhow::Context;

use super::unsaved::{editor_command, run_editor};

/// What a new file starts with. Prose has a blank after the `#`, and a setting has none.
pub const TEMPLATE: &str = include_str!("config_template.toml");

/// Let the human edit the config file. If there is none yet, they get a template, which
/// does not stay if they leave it as it is. Returns whether the file has changed.
pub fn edit_config_interactive(path: &Path) -> anyhow::Result<bool> {
    edit_config(path, &editor_command())
}

fn edit_config(path: &Path, editor: &str) -> anyhow::Result<bool> {
    let is_new = begin_with_template(path)?;
    let before = fs::read(path).ok();
    let ended = run_editor(editor, path);
    let after = fs::read(path).ok();
    if is_new && after.as_deref() == Some(TEMPLATE.as_bytes()) {
        fs::remove_file(path).with_context(|| format!("remove {}", path.display()))?;
    }
    ended?;
    Ok(after != before)
}

/// Returns whether there was no file. Others may read the new one at any time: it sets
/// nothing, however much of it is written.
fn begin_with_template(path: &Path) -> anyhow::Result<bool> {
    let context = || format!("write {}", path.display());
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).with_context(context)?;
    }
    let mut file = match File::create_new(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::AlreadyExists => return Ok(false),
        Err(error) => return Err(error).with_context(context),
    };
    if let Err(error) = file.write_all(TEMPLATE.as_bytes()) {
        let _ = fs::remove_file(path);
        return Err(error).with_context(context);
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::config::Config;
    use crate::domain::machine_color::ColorName;

    #[test]
    fn a_new_file_starts_as_a_template_and_only_stays_if_it_changes() {
        let dir = tempfile::tempdir().expect("tempdir");
        // Its directory need not be there either.
        let path = dir.path().join("config/config.toml");
        for editor in ["true", "touch"] {
            assert!(!edit_config(&path, editor).expect("edit"), "{editor}");
            assert!(!path.exists(), "{editor}");
        }
        let error = edit_config(&path, "false").expect_err("the editor fails");
        assert!(error.to_string().contains("editor exited"), "{error}");
        assert!(!path.exists());

        let seen = dir.path().join("seen");
        let editor = format!(
            "cp \"$1\" '{}'; printf 'default_sprint_days = 7' >>",
            seen.display()
        );
        assert!(edit_config(&path, &editor).expect("edit"));
        assert_eq!(fs::read_to_string(&seen).expect("seen"), TEMPLATE);
        let config = Config::load_from(&path).expect("config");
        assert_eq!(config.default_sprint_days, Some(7));
    }

    #[test]
    fn a_file_that_is_there_opens_as_it_is_and_stays() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        // Also if it is the template, as another board that is editing it has left it.
        for text in ["", "# mine\n", TEMPLATE] {
            fs::write(&path, text).expect("write");
            assert!(!edit_config(&path, "true").expect("edit"));
            assert_eq!(fs::read_to_string(&path).expect("read"), text);
        }
        assert!(edit_config(&path, "printf '# other' >").expect("edit"));
        // What was written before the editor failed stays as well.
        edit_config(&path, "f() { printf '# new' > \"$1\"; false; }; f").expect_err("it fails");
        assert_eq!(fs::read_to_string(&path).expect("read"), "# new");
    }

    #[test]
    fn the_template_sets_nothing_until_a_setting_is_uncommented() {
        assert!(
            TEMPLATE
                .lines()
                .all(|it| it.is_empty() || it.starts_with('#'))
        );
        let setting = |line: &str| {
            let text = line.strip_prefix('#')?;
            (!text.is_empty() && !text.starts_with(' ')).then(|| text.to_string())
        };
        let settings: Vec<String> = TEMPLATE.lines().filter_map(setting).collect();
        let config: Config = toml::from_str(&settings.join("\n")).expect("valid settings");
        assert_eq!(config.workspace_mode.as_deref(), Some("worktree"));
        assert_eq!(config.ui.locale(), "zh");
        assert_eq!(config.finalize.agent.as_deref(), Some("claude"));
        assert_eq!(config.machine("mini").alias.as_deref(), Some("Mac mini"));
        assert_eq!(config.machine_colors()["mini"], "violet");
    }

    /// The part of `text` after `start` and before `end`.
    fn between<'a>(text: &'a str, start: &str, end: &str) -> &'a str {
        let (_, rest) = text.split_once(start).expect(start);
        rest.split_once(end).expect(end).0
    }

    /// Each place that lists the names of the colours has all of them, and no others, in the order
    /// of `ColorName`.
    #[test]
    fn the_template_and_the_documents_list_every_name_of_a_colour() {
        let names = ColorName::ALL.map(ColorName::as_str);
        let listed = TEMPLATE
            .lines()
            .filter_map(|line| line.strip_prefix("#   ")?.split_whitespace().next());
        assert_eq!(listed.collect::<Vec<_>>(), names, "the template");

        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let read = |path: &str| fs::read_to_string(root.join(path)).expect(path);
        for (path, heading) in [
            ("docs/machines.md", "\n### Machine colours\n"),
            ("docs/machines.zh-CN.md", "\n### 机器颜色\n"),
        ] {
            let text = read(path);
            let rows = between(&text, heading, "\n### ").lines();
            let listed = rows.filter_map(|row| row.strip_prefix("| `")?.split('`').next());
            assert_eq!(listed.collect::<Vec<_>>(), names, "{path}");
        }

        let path = "skills/herdr-scrum/references/cli.md";
        let text = read(path);
        let start = "changes only the colour of the machine on the board:";
        let listed = between(&text, start, " or `\"#rrggbb\"`").split('`');
        assert_eq!(
            listed.skip(1).step_by(2).collect::<Vec<_>>(),
            names,
            "{path}"
        );
    }
}
