use anyhow::{Context, anyhow};

use crate::cli::{ReportArgs, ReportBurndownArgs, ReportCommand, ReportFormat, ReportSnapshotArgs};
use crate::commands::context::resolve_board;
use crate::domain::{Sprint, SprintSnapshot};
use crate::store::Store;

pub fn run(args: ReportArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    match args.command {
        ReportCommand::Snapshot(args) => snapshot(args, board_arg),
        ReportCommand::Burndown(args) => burndown(args, board_arg),
    }
}

fn snapshot(args: ReportSnapshotArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;

    match store.snapshot_sprint(board.id)? {
        Some(snapshot) if args.json => {
            println!("{}", serde_json::to_string_pretty(&snapshot)?);
        }
        Some(snapshot) => {
            println!(
                "{} · remaining {} points · done {} points",
                snapshot.day, snapshot.remaining_points, snapshot.done_points
            );
        }
        None if args.json => println!("null"),
        None => println!("no active sprint on board {}", board.slug),
    }
    Ok(())
}

fn burndown(args: ReportBurndownArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let sprint = select_sprint(&store, board.id, args.sprint.as_deref())?;
    let snapshots = store.list_snapshots(sprint.id)?;

    let output = match args.format {
        ReportFormat::Json => serde_json::to_string_pretty(&serde_json::json!({
            "sprint": sprint,
            "snapshots": snapshots,
        }))?,
        ReportFormat::Md => render_markdown(&sprint, &snapshots),
    };

    match args.out.as_deref() {
        Some(path) => {
            std::fs::write(path, &output).with_context(|| format!("write {path}"))?;
            println!("wrote {path}");
        }
        None => print!("{output}"),
    }
    Ok(())
}

fn select_sprint(store: &Store, board_id: i64, name: Option<&str>) -> anyhow::Result<Sprint> {
    if let Some(name) = name {
        return store
            .sprint_by_name(board_id, name)?
            .ok_or_else(|| anyhow!("sprint not found: {name}"));
    }
    if let Some(sprint) = store.current_sprint(board_id)? {
        return Ok(sprint);
    }
    store
        .last_closed_sprint(board_id)?
        .ok_or_else(|| anyhow!("no active or closed sprint on this board"))
}

fn render_markdown(sprint: &Sprint, snapshots: &[SprintSnapshot]) -> String {
    let mut out = String::new();
    out.push_str(&format!("# Burndown · {}\n\n", sprint.name));
    out.push_str(&format!(
        "{} → {} · {}\n\n",
        sprint.starts_on, sprint.ends_on, sprint.state
    ));

    if snapshots.is_empty() {
        out.push_str(
            "_No snapshots recorded. Run `herdr-scrum report snapshot` while the sprint is active._\n",
        );
        return out;
    }

    out.push_str("| Day | Remaining | Done |\n");
    out.push_str("|---|---:|---:|\n");
    for snapshot in snapshots {
        out.push_str(&format!(
            "| {} | {} | {} |\n",
            snapshot.day, snapshot.remaining_points, snapshot.done_points
        ));
    }

    out.push_str("\nRemaining:\n\n");
    let max = snapshots
        .iter()
        .map(|snapshot| snapshot.remaining_points)
        .max()
        .unwrap_or(0)
        .max(1);
    for snapshot in snapshots {
        let width = usize::try_from(u64::from(snapshot.remaining_points) * 40 / u64::from(max))
            .unwrap_or(40);
        let bar = format!("{}{}", "#".repeat(width), "-".repeat(40 - width));
        out.push_str(&format!(
            "{}  {:>3}  {}\n",
            snapshot.day, snapshot.remaining_points, bar
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::SprintState;

    fn sprint() -> Sprint {
        Sprint {
            id: 1,
            board_id: 1,
            name: "sprint-1".to_string(),
            goal: None,
            starts_on: "2026-12-01".to_string(),
            ends_on: "2026-12-14".to_string(),
            state: SprintState::Active,
            velocity_points: None,
            created_at: "2026-12-01T00:00:00Z".to_string(),
            closed_at: None,
            requirements_path: None,
            capacity_points: None,
        }
    }

    #[test]
    fn renders_a_markdown_table_and_bars() {
        let snapshots = vec![
            SprintSnapshot {
                sprint_id: 1,
                day: "2026-12-01".to_string(),
                remaining_points: 8,
                done_points: 0,
            },
            SprintSnapshot {
                sprint_id: 1,
                day: "2026-12-02".to_string(),
                remaining_points: 5,
                done_points: 3,
            },
        ];
        let markdown = render_markdown(&sprint(), &snapshots);
        assert!(markdown.contains("# Burndown · sprint-1"));
        assert!(markdown.contains("| 2026-12-02 | 5 | 3 |"));
        assert!(markdown.contains("Remaining:"));
        assert!(markdown.contains("#####"));
    }

    #[test]
    fn explains_when_there_are_no_snapshots() {
        let markdown = render_markdown(&sprint(), &[]);
        assert!(markdown.contains("No snapshots recorded"));
    }
}
