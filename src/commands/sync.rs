use anyhow::Context;

use crate::cli::SyncArgs;
use crate::commands::context::resolve_board;
use crate::herdr::Herdr;
use crate::service::refresh_board_badges;
use crate::store::{AgentStateUpdate, Store};

pub fn run(args: SyncArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let herdr = Herdr::new();
    let agents = herdr.agents().context("read herdr agents")?;

    let updates = agents
        .agents
        .iter()
        .map(|agent| AgentStateUpdate {
            pane_id: agent.pane_id.clone(),
            agent_name: agent.name.clone(),
            status: agent
                .agent_status
                .clone()
                .unwrap_or_else(|| "unknown".to_string()),
        })
        .collect::<Vec<_>>();

    let changes = store.apply_agent_states(board.id, &updates)?;
    let badged = refresh_board_badges(&store, &board)?;

    if args.json {
        println!("{}", serde_json::to_string_pretty(&changes)?);
        return Ok(());
    }

    if changes.is_empty() {
        println!("no agent-driven status changes");
    }

    for change in changes {
        println!(
            "{}: {} -> {} (agent {})",
            change.key,
            change.from.label(),
            change.to.label(),
            change.agent_status
        );
    }
    println!("updated badges on {badged} item(s)");

    Ok(())
}
