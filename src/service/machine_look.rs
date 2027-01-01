//! How the human wants a Machine to be shown, its alias and its colour: setting both in
//! `config.toml` for them, from the command line and from the board.
//!
//! They are set on the Main Machine, and the others get them with the copies of its boards, see
//! [`shown_aliases`](super::shown_aliases) and [`shown_colors`](super::shown_colors).

use std::collections::BTreeSet;
use std::path::Path;

use anyhow::{Context, bail};

use super::setting_text::with_machine_setting;
use super::whole_file::change_file;
use crate::config::Config;
use crate::domain::machine_color::NoMachineColor;
use crate::domain::{AliasProblem, Board, JoinedBoard, MachineColor, machine_alias};
use crate::store::{Store, StoreError};

/// What is to become of one setting.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Change {
    #[default]
    Keep,
    Clear,
    /// To what the human has written.
    Set(String),
}

impl Change {
    /// What the setting is afterwards if it is `now` at present.
    fn applied_to(self, now: &Option<String>) -> Option<String> {
        match self {
            Self::Keep => now.clone(),
            Self::Clear => None,
            Self::Set(value) => Some(value),
        }
    }
}

/// What is to become of how a Machine is shown.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LookChange {
    pub alias: Change,
    pub color: Change,
}

/// Why an alias or a colour was not set. Nothing was written then.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LookRefusal {
    /// What this computer has in its settings counts for none of the boards that are meant.
    #[error(
        "aliases and colours of machines are set on the main machine; for board {board}, run this \
         on {machine}"
    )]
    OnMainMachine { board: String, machine: String },
    #[error("there is no machine {name}; {}", known_names(.known))]
    Unknown { name: String, known: Vec<String> },
    #[error(transparent)]
    Alias(#[from] AliasProblem),
    #[error(transparent)]
    Color(#[from] NoMachineColor),
}

fn known_names(known: &[String]) -> String {
    if known.is_empty() {
        return "no machines are known yet".to_string();
    }
    format!("there are: {}", known.join(", "))
}

/// The Machines whose look can be set: those that the Hub knows, or without a connection to it
/// those of the boards here, and those that have settings already.
pub fn known_machines(store: &Store, config: &Config) -> Result<BTreeSet<String>, StoreError> {
    let mut known: BTreeSet<String> = config.machines.keys().cloned().collect();
    match store.hub()? {
        Some(hub) => known.extend(hub.machines.into_iter().map(|machine| machine.name)),
        None => {
            for board in store.list_boards()? {
                known.extend(store.known_machines(board.id)?);
            }
        }
    }
    Ok(known)
}

/// The Joined Board whose Main Machine decides how the Machines are shown, or `None` if this
/// computer does. `board` is the one that the human is looking at. Without one, it is enough that
/// this computer shares a board, or has joined none.
pub fn decided_elsewhere(
    store: &Store,
    board: Option<&Board>,
) -> Result<Option<JoinedBoard>, StoreError> {
    match board {
        Some(board) => store.joined_board(board.id),
        None if store.shared_boards()?.is_empty() => Ok(store.joined_boards()?.into_iter().next()),
        None => Ok(None),
    }
}

/// Refuse a Machine that nobody knows.
pub fn guard_known(store: &Store, config: &Config, name: &str) -> anyhow::Result<()> {
    let known = known_machines(store, config)?;
    if known.contains(name) {
        return Ok(());
    }
    let label = |known: &String| match config.display_name(known) {
        shown if shown != known => format!("{known} ({shown})"),
        _ => known.clone(),
    };
    Err(LookRefusal::Unknown {
        name: name.to_string(),
        known: known.iter().map(label).collect(),
    }
    .into())
}

/// Set how the Machine `name` is shown, in the config file at `path`. Everything else in there
/// stays as it is, byte for byte. Returns whether anything has changed.
///
/// A file that is wrong already is left alone, and so is one that would be wrong afterwards.
pub fn change_look(
    store: &Store,
    board: Option<&Board>,
    path: &Path,
    name: &str,
    change: &LookChange,
) -> anyhow::Result<bool> {
    if let Some(joined) = decided_elsewhere(store, board)? {
        return Err(LookRefusal::OnMainMachine {
            board: joined.slug,
            machine: joined.main_machine,
        }
        .into());
    }
    change_file(path, |raw| {
        let config = Config::parse(raw, path)
            .context("nothing was written, because the settings have a mistake already")?;
        guard_known(store, &config, name)?;
        let alias = match &change.alias {
            Change::Set(text) => Change::Set(own_alias(store, &config, name, text)?),
            other => other.clone(),
        };
        let color = match &change.color {
            Change::Set(text) => {
                let color: MachineColor = text.parse().map_err(LookRefusal::from)?;
                Change::Set(color.to_string())
            }
            other => other.clone(),
        };
        let now = config.machine(name);
        let (alias, color) = (alias.applied_to(&now.alias), color.applied_to(&now.color));
        let mut text = raw.to_string();
        for (key, now, wanted) in [("alias", &now.alias, &alias), ("color", &now.color, &color)] {
            // What says the same in other words stays.
            if wanted != now {
                text = with_machine_setting(&text, name, key, wanted.as_deref())?;
            }
        }
        if text == raw {
            return Ok(None);
        }
        let written = Config::parse(&text, path)
            .context("nothing was written, because the settings would have a mistake")?;
        let now = written.machine(name);
        if (now.alias, now.color) != (alias, color) || others(raw, name)? != others(&text, name)? {
            bail!(
                "nothing was written, because this would change other settings in {}; \
                 write the alias and the colour of {name} yourself",
                path.display()
            );
        }
        Ok(Some(text))
    })
}

/// All settings in `raw` but the two of the Machine `name` that are changed here.
fn others(raw: &str, name: &str) -> Result<toml::Table, toml::de::Error> {
    let mut settings: toml::Table = toml::from_str(raw)?;
    let machines = settings.get_mut("machines");
    if let Some(machines) = machines.and_then(toml::Value::as_table_mut) {
        if let Some(own) = machines.get_mut(name).and_then(toml::Value::as_table_mut) {
            own.remove("alias");
            own.remove("color");
            if own.is_empty() {
                machines.remove(name);
            }
        }
        if machines.is_empty() {
            settings.remove("machines");
        }
    }
    Ok(settings)
}

/// The alias `text` for the Machine `name`, unless it stands for another one.
fn own_alias(store: &Store, config: &Config, name: &str, text: &str) -> anyhow::Result<String> {
    let alias = machine_alias(text).map_err(LookRefusal::from)?;
    let mut others = config.machines.iter().filter(|(other, _)| *other != name);
    if let Some((other, _)) = others.find(|(_, it)| it.alias.as_ref() == Some(&alias)) {
        let other = other.clone();
        return Err(LookRefusal::from(AliasProblem::Taken { alias, other }).into());
    }
    if alias != name && known_machines(store, config)?.contains(&alias) {
        return Err(LookRefusal::from(AliasProblem::NameOfAnother(alias)).into());
    }
    Ok(alias)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;

    use super::*;
    use crate::config::ConfigError;
    use crate::domain::NewItem;
    use crate::service::moves::tests::new_item;
    use crate::store::connect_to_sample_hub;

    /// A computer whose hub knows `air`, `mini` and others, and its config file.
    struct Desk {
        store: Store,
        dir: tempfile::TempDir,
    }

    impl Desk {
        fn new(config: &str) -> Self {
            let mut store = Store::open_in_memory().expect("open");
            connect_to_sample_hub(&mut store);
            let dir = tempfile::tempdir().expect("tempdir");
            let desk = Self { store, dir };
            fs::write(desk.path(), config).expect("write");
            desk
        }

        fn path(&self) -> std::path::PathBuf {
            self.dir.path().join("config.toml")
        }

        fn text(&self) -> String {
            fs::read_to_string(self.path()).expect("read")
        }

        fn change(&self, name: &str, alias: Change, color: Change) -> anyhow::Result<bool> {
            let change = LookChange { alias, color };
            change_look(&self.store, None, &self.path(), name, &change)
        }
    }

    fn to(text: &str) -> Change {
        Change::Set(text.to_string())
    }

    #[test]
    fn both_are_set_changed_and_cleared_and_all_else_stays() {
        let before =
            "# mine\n[machines.mini]  # cellar\npriority = 2 # low\n\n[ui]\nlocale = \"zh\"";
        let desk = Desk::new(before);
        assert!(
            desk.change("mini", to(" M6 主机 "), to("Violet"))
                .expect("set")
        );
        let with = |look: &str| before.replace("# low\n", &format!("# low\n{look}"));
        let both = with("alias = \"M6 主机\"\ncolor = \"violet\"\n");
        assert_eq!(desk.text(), both);
        assert!(
            !desk
                .change("mini", to("M6 主机"), to("VIOLET"))
                .expect("as it is")
        );
        assert!(
            !desk
                .change("mini", Change::Keep, Change::Keep)
                .expect("as it is")
        );
        assert_eq!(desk.text(), both);

        assert!(
            desk.change("mini", Change::Keep, to("#A98BFB"))
                .expect("set")
        );
        let look = "alias = \"M6 主机\"\ncolor = \"#a98bfb\"\n";
        assert_eq!(desk.text(), with(look));
        assert!(
            desk.change("mini", Change::Clear, Change::Clear)
                .expect("cleared")
        );
        assert_eq!(desk.text(), before);
        assert!(
            !desk
                .change("mini", Change::Clear, Change::Clear)
                .expect("as it is")
        );
    }

    #[test]
    fn what_is_wrong_is_refused_and_nothing_is_written() {
        let before = "[machines.air]\nalias = \"M4\"\n";
        let desk = Desk::new(before);
        let wide = "x".repeat(21);
        for (name, alias, color, problem) in [
            ("mini", to(" "), Change::Keep, "alias must not be empty"),
            (
                "mini",
                to("a\tb"),
                to("sky"),
                "alias must not contain control characters",
            ),
            (
                "mini",
                to(&wide),
                Change::Keep,
                "alias must be at most 20 columns wide, not 21",
            ),
            (
                "mini",
                to("M4"),
                Change::Keep,
                "alias \"M4\" is already the alias of air",
            ),
            // It has no section yet.
            (
                "air",
                to("mini"),
                Change::Keep,
                "alias must not be the name of another machine: mini",
            ),
            ("mini", to("M6"), to("red"), "color must be one of cyan, "),
            (
                "mini",
                Change::Keep,
                to("#a98bf"),
                "or like \"#a98bfb\", not \"#a98bf\"",
            ),
            (
                "M4",
                to("M6"),
                Change::Keep,
                "there is no machine M4; there are: air (M4), ",
            ),
        ] {
            let error = desk.change(name, alias, color).expect_err(problem);
            assert!(error.downcast_ref::<LookRefusal>().is_some(), "{error}");
            assert!(error.to_string().contains(problem), "{error}");
            assert_eq!(desk.text(), before);
        }
    }

    #[test]
    fn a_file_with_a_mistake_is_left_alone() {
        for before in [
            "[machines.mini]\nalias = \"M6\"\nalais = 1\n",
            "[machines.mini\n",
            "[machines.mini]\nalias = \"M6\"\n[machines.air]\nalias = \"M6\"\n",
        ] {
            let desk = Desk::new(before);
            let error = desk.change("mini", to("M4"), Change::Clear);
            let error = error.expect_err("a mistake");
            assert!(error.downcast_ref::<ConfigError>().is_some(), "{error:#}");
            assert!(error.to_string().starts_with("nothing was written"));
            assert_eq!(desk.text(), before);
        }
    }

    #[test]
    fn a_link_to_the_dotfiles_stays() {
        let desk = Desk::new("# mine\n");
        let dotfiles = desk.dir.path().join("dotfiles.toml");
        fs::rename(desk.path(), &dotfiles).expect("move");
        symlink("dotfiles.toml", desk.path()).expect("link");
        assert!(desk.change("mini", to("M6"), Change::Keep).expect("set"));
        assert!(desk.path().is_symlink());
        let text = fs::read_to_string(&dotfiles).expect("read");
        assert_eq!(text, "# mine\n\n[machines.mini]\nalias = \"M6\"\n");
    }

    #[test]
    fn without_a_hub_the_machines_of_the_boards_are_known() {
        let mut store = Store::open_in_memory().expect("open");
        let config: Config = toml::from_str("[machines.vps]\nassign = false\n").expect("config");
        let board = store
            .get_or_create_board("web", "web", None)
            .expect("board");
        let new = NewItem {
            machine: Some("mini".to_string()),
            ..new_item("work")
        };
        store.create_item(board.id, &new, None).expect("item");
        let known = known_machines(&store, &config).expect("read");
        assert_eq!(known.into_iter().collect::<Vec<_>>(), ["mini", "vps"]);
    }
}
