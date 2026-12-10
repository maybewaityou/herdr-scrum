use anyhow::Context;

use crate::cli::{ExportArgs, ExportFormat};
use crate::commands::context::resolve_board;
use crate::domain::{Board, Item, Sprint, Status};
use crate::store::{ItemFilter, SprintFilter, Store};

pub fn run(args: ExportArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let sprint = store.current_sprint(board.id)?;
    let items = store.list_items(
        board.id,
        ItemFilter {
            status: None,
            sprint: SprintFilter::All,
            include_archived: false,
        },
    )?;

    let output = match args.format {
        ExportFormat::Json => serde_json::to_string_pretty(&serde_json::json!({
            "board": board,
            "sprint": sprint,
            "items": items,
        }))?,
        ExportFormat::Md => render_markdown(&board, sprint.as_ref(), &items),
    };

    println!("{output}");
    if let Some(path) = args.out.as_deref() {
        std::fs::write(path, &output).with_context(|| format!("write {path}"))?;
        println!("wrote {path}");
    }

    Ok(())
}

fn render_markdown(board: &Board, sprint: Option<&Sprint>, items: &[Item]) -> String {
    let mut out = String::new();
    out.push_str(&format!("# Board: {}\n\n", board.name));

    match sprint {
        Some(sprint) => {
            out.push_str(&format!(
                "Sprint: {} ({} -> {})",
                sprint.name, sprint.starts_on, sprint.ends_on
            ));
            if let Some(goal) = &sprint.goal {
                out.push_str(&format!(" — {goal}"));
            }
            out.push_str("\n\n");
        }
        None => out.push_str("No active sprint.\n\n"),
    }

    for status in Status::BOARD {
        let group = items
            .iter()
            .filter(|item| item.status == status)
            .collect::<Vec<_>>();
        out.push_str(&format!("## {} ({})\n\n", status.label(), group.len()));

        if group.is_empty() {
            out.push_str("_None._\n\n");
            continue;
        }

        for item in group {
            let points = item
                .points
                .map(|points| format!(" · {points}pt"))
                .unwrap_or_default();
            let agent = item
                .agent_name
                .as_ref()
                .map(|agent| format!(" · {agent}"))
                .unwrap_or_default();
            out.push_str(&format!(
                "- **{}** {} — P{}{}{}\n",
                item.key, item.title, item.priority, points, agent
            ));
        }
        out.push('\n');
    }

    out
}
