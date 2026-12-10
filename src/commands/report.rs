use anyhow::{Context, anyhow};

use crate::cli::{
    ReportArgs, ReportBurndownArgs, ReportCommand, ReportCycleArgs, ReportFormat,
    ReportSnapshotArgs, ReportVelocityArgs,
};
use crate::commands::context::resolve_board;
use crate::domain::{Sprint, SprintSnapshot, SprintState};
use crate::store::{ItemTiming, Store};

pub fn run(args: ReportArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    match args.command {
        ReportCommand::Snapshot(args) => snapshot(args, board_arg),
        ReportCommand::Burndown(args) => burndown(args, board_arg),
        ReportCommand::Velocity(args) => velocity(args, board_arg),
        ReportCommand::Cycle(args) => cycle(args, board_arg),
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

    write_output(&output, args.out.as_deref())
}

fn velocity(args: ReportVelocityArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let mut sprints: Vec<Sprint> = store
        .list_sprints(board.id)?
        .into_iter()
        .filter(|sprint| sprint.state == SprintState::Closed)
        .collect();
    sprints.truncate(args.last);

    let output = match args.format {
        ReportFormat::Json => {
            serde_json::to_string_pretty(&serde_json::json!({ "sprints": sprints }))?
        }
        ReportFormat::Md => render_velocity(&sprints),
    };
    write_output(&output, args.out.as_deref())
}

fn cycle(args: ReportCycleArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let timings = store.item_timings(board.id)?;

    let output = match args.format {
        ReportFormat::Json => {
            let lead: Vec<i64> = timings
                .iter()
                .filter_map(|item| item.lead_minutes)
                .collect();
            let cycle: Vec<i64> = timings
                .iter()
                .filter_map(|item| item.cycle_minutes)
                .collect();
            serde_json::to_string_pretty(&serde_json::json!({
                "items": timings,
                "summary": {
                    "count": timings.len(),
                    "average_lead_minutes": average(&lead),
                    "median_lead_minutes": median(&lead),
                    "average_cycle_minutes": average(&cycle),
                    "median_cycle_minutes": median(&cycle),
                },
            }))?
        }
        ReportFormat::Md => render_cycle(&timings),
    };
    write_output(&output, args.out.as_deref())
}

fn write_output(output: &str, out: Option<&str>) -> anyhow::Result<()> {
    match out {
        Some(path) => {
            std::fs::write(path, output).with_context(|| format!("write {path}"))?;
            println!("wrote {path}");
        }
        None => print!("{output}"),
    }
    Ok(())
}

fn render_velocity(sprints: &[Sprint]) -> String {
    if sprints.is_empty() {
        return "_No closed sprints yet._\n".to_string();
    }

    let mut out = String::from("# Velocity\n\n");
    out.push_str("| Sprint | Start | End | Committed | Done | Completion |\n");
    out.push_str("|---|---|---|---:|---:|---:|\n");
    let mut done_total = 0u32;
    let mut counted = 0u32;
    for sprint in sprints {
        let done = sprint.velocity_points.unwrap_or(0);
        done_total += done;
        counted += 1;
        let committed = sprint
            .committed_points
            .map(|points| points.to_string())
            .unwrap_or_else(|| "-".to_string());
        let completion = match sprint.committed_points {
            Some(points) if points > 0 => done
                .checked_mul(100)
                .map(|value| format!("{}%", value / points))
                .unwrap_or_else(|| "-".to_string()),
            _ => "-".to_string(),
        };
        out.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} |\n",
            sprint.name, sprint.starts_on, sprint.ends_on, committed, done, completion
        ));
    }
    if let Some(average) = done_total.checked_div(counted) {
        out.push_str(&format!(
            "\nAverage velocity: {average} points over {counted} sprint(s).\n"
        ));
    }
    out
}

fn render_cycle(timings: &[ItemTiming]) -> String {
    if timings.is_empty() {
        return "_No completed items yet._\n".to_string();
    }

    let mut out = String::from("# Cycle time\n\n");
    out.push_str("| Item | Lead | Cycle |\n");
    out.push_str("|---|---:|---:|\n");
    for item in timings {
        out.push_str(&format!(
            "| {} | {} | {} |\n",
            item.key,
            format_minutes(item.lead_minutes),
            format_minutes(item.cycle_minutes)
        ));
    }

    let lead: Vec<i64> = timings
        .iter()
        .filter_map(|item| item.lead_minutes)
        .collect();
    let cycle: Vec<i64> = timings
        .iter()
        .filter_map(|item| item.cycle_minutes)
        .collect();
    out.push_str(&format!(
        "\nLead: avg {} · median {}\n",
        format_minutes(average(&lead)),
        format_minutes(median(&lead))
    ));
    out.push_str(&format!(
        "Cycle: avg {} · median {}\n",
        format_minutes(average(&cycle)),
        format_minutes(median(&cycle))
    ));
    out
}

fn average(values: &[i64]) -> Option<i64> {
    if values.is_empty() {
        None
    } else {
        Some(values.iter().sum::<i64>() / values.len() as i64)
    }
}

fn median(values: &[i64]) -> Option<i64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    Some(sorted[sorted.len() / 2])
}

fn format_minutes(minutes: Option<i64>) -> String {
    match minutes {
        Some(minutes) if minutes >= 60 => {
            format!("{}h {}m", minutes / 60, minutes % 60)
        }
        Some(minutes) => format!("{minutes}m"),
        None => "-".to_string(),
    }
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
            committed_points: None,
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

    #[test]
    fn renders_velocity_with_committed_and_completion() {
        let mut closed = sprint();
        closed.state = SprintState::Closed;
        closed.velocity_points = Some(5);
        closed.committed_points = Some(8);
        let markdown = render_velocity(&[closed]);
        assert!(markdown.contains("| sprint-1 |"));
        assert!(markdown.contains("| 8 | 5 | 62% |"), "markdown: {markdown}");
        assert!(markdown.contains("Average velocity: 5 points"));
    }

    #[test]
    fn renders_cycle_times_in_hours() {
        let timings = vec![ItemTiming {
            key: "S-1".to_string(),
            lead_minutes: Some(120),
            cycle_minutes: Some(60),
        }];
        let markdown = render_cycle(&timings);
        assert!(markdown.contains("| S-1 | 2h 0m | 1h 0m |"));
        assert!(markdown.contains("Lead: avg 2h 0m"));
    }
}
