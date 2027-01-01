//! `hub machine`: what the board calls a Machine, and in which colour it shows it.

use anyhow::{Context, bail};

use super::context::{Ctx, find_board_unseen, look_up_place};
use crate::cli::HubMachineArgs;
use crate::config::{Config, plugin_config_dir};
use crate::domain::{Board, JoinedBoard};
use crate::service::machine_look::{
    Change, LookChange, LookRefusal, change_look, decided_elsewhere, guard_known,
};
use crate::service::{aliases_in_copy, colors_in_copy, joined_boards};
use crate::store::Store;

pub fn run(args: HubMachineArgs, board: Option<&str>) -> anyhow::Result<()> {
    let change = LookChange {
        alias: change_to(args.alias, args.clear_alias),
        color: change_to(args.color, args.clear_color),
    };
    if matches!(&change.alias, Change::Set(alias) if alias.trim().is_empty()) {
        bail!("alias must not be empty; --clear-alias removes it");
    }
    let path = plugin_config_dir().join("config.toml");
    let (store, board) = place(board)?;
    let changed = if change != LookChange::default() {
        change_look(&store, board.as_ref(), &path, &args.name, &change).map_err(|error| {
            // A wrong alias or colour names the Machine it belongs to, as in the settings.
            if matches!(
                error.downcast_ref::<LookRefusal>(),
                Some(LookRefusal::Alias(_) | LookRefusal::Color(_))
            ) {
                anyhow::anyhow!("machine {}: {error}", args.name)
            } else {
                error
            }
        })?
    } else {
        false
    };

    let decided = decided_elsewhere(&store, board.as_ref())?;
    let (alias, color) = match &decided {
        Some(joined) => {
            // A joined board takes how a machine is shown from its copy, so a mistake in this
            // computer's own settings does not keep the human from reading it.
            if change == LookChange::default()
                && let Ok(config) = Config::load_from(&path)
            {
                guard_known(&store, &config, &args.name)?;
            }
            look_in_copy(&store, joined, &args.name)?
        }
        None => {
            let config = Config::load_from(&path)?;
            // A change already checked the name before writing; clearing its last setting can
            // remove the only place the name was known from the file.
            if change == LookChange::default() {
                guard_known(&store, &config, &args.name)?;
            }
            let settings = config.machine(&args.name);
            (settings.alias, settings.color)
        }
    };
    let main_machine = decided.map(|joined| joined.main_machine);
    if args.json {
        let look = serde_json::json!({
            "name": args.name,
            "alias": alias,
            "color": color,
            "main_machine": main_machine,
            "changed": changed,
        });
        println!("{}", serde_json::to_string_pretty(&look)?);
        return Ok(());
    }
    println!("{}", args.name);
    println!("  alias: {}", alias.as_deref().unwrap_or("none"));
    println!("  color: {}", color.as_deref().unwrap_or("automatic"));
    if let Some(machine) = main_machine {
        println!("  both are set on the main machine {machine}");
    }
    Ok(())
}

fn change_to(text: Option<String>, clear: bool) -> Change {
    match text {
        Some(text) => Change::Set(text),
        None if clear => Change::Clear,
        None => Change::Keep,
    }
}

/// The board that the user is at, if there is one. Machines belong to none, so it is no mistake to
/// be somewhere else.
fn place(board: Option<&str>) -> anyhow::Result<(Store, Option<Board>)> {
    // A mistake in the settings is reported with what was to be done.
    let config = Config::try_load().unwrap_or_default();
    let ctx = Ctx {
        board,
        config: &config,
    };
    if board.is_some() {
        let (store, board) = look_up_place(ctx)?;
        return Ok((store, Some(board)));
    }
    if let Ok((store, board)) = find_board_unseen(ctx)
        && store.board_by_id(board.id)?.is_some()
    {
        return Ok((store, Some(board)));
    }
    let store = Store::open_default_for_reading().context("open scrum database")?;
    Ok((store, None))
}

/// The alias and the colour that the copy of a Joined Board has for the Machine `name`.
fn look_in_copy(
    store: &Store,
    joined: &JoinedBoard,
    name: &str,
) -> anyhow::Result<(Option<String>, Option<String>)> {
    let JoinedBoard {
        slug, main_machine, ..
    } = joined;
    let copy = joined_boards::open_copy(store, joined)
        .with_context(|| format!("cannot open the copy of board {slug} from {main_machine}"))?;
    let Some(copy) = copy else {
        bail!(
            "how {name} is shown is decided on {main_machine}, and there is no copy of its board \
             {slug} here yet"
        );
    };
    let color = colors_in_copy(&copy.store)?.remove(name);
    Ok((
        aliases_in_copy(&copy.store)?.remove(name),
        color.map(|color| color.to_string()),
    ))
}
