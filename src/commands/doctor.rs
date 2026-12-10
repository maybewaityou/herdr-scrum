use crate::config;
use crate::herdr::{Herdr, PluginContext};
use crate::store::Store;

pub fn run() -> anyhow::Result<()> {
    println!("herdr-scrum {}", env!("CARGO_PKG_VERSION"));
    println!("plugin id: {}", config::PLUGIN_ID);
    println!("herdr binary: {}", config::herdr_bin_path());
    println!("socket: {}", config::socket_path().display());
    println!("config dir: {}", config::plugin_config_dir().display());
    println!("state dir: {}", config::plugin_state_dir().display());
    println!("database: {}", config::db_path().display());

    let planner = config::Config::load().sprint_planner.resolve();
    println!("sprint planner: {:?} ({})", planner.kind, planner.program);

    match PluginContext::from_env() {
        Some(context) => {
            println!(
                "plugin context: workspace={} pane={} cwd={}",
                context.workspace_id.as_deref().unwrap_or("-"),
                context.focused_pane_id.as_deref().unwrap_or("-"),
                context.workspace_cwd.as_deref().unwrap_or("-"),
            );
        }
        None => println!("plugin context: not set (run from a Herdr plugin action to populate it)"),
    }

    match Store::open_default() {
        Ok(store) => match store.list_boards() {
            Ok(boards) => println!("boards: {}", boards.len()),
            Err(error) => println!("boards: ERROR {error}"),
        },
        Err(error) => println!("database: ERROR {error}"),
    }

    let herdr = Herdr::new();

    match herdr.version() {
        Ok(version) => println!("herdr version: {version}"),
        Err(error) => println!("herdr version: ERROR {error}"),
    }

    match herdr.workspaces() {
        Ok(list) => println!("workspaces: {}", list.workspaces.len()),
        Err(error) => println!("workspaces: ERROR {error}"),
    }

    match herdr.agents() {
        Ok(list) => println!("agents: {}", list.agents.len()),
        Err(error) => println!("agents: ERROR {error}"),
    }

    Ok(())
}
