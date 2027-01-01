//! `report`: burndown, cumulative flow, velocity, cycle times, aging items and Impediments.

use anyhow::{Context, anyhow};
use jiff::{Timestamp, ZonedDateTime};

use crate::cli::{
    ReportAgingArgs, ReportArgs, ReportBurndownArgs, ReportCommand, ReportCycleArgs,
    ReportFlowArgs, ReportFormat, ReportImpedimentsArgs, ReportSnapshotArgs, ReportVelocityArgs,
};
use crate::commands::context::{Ctx, look_up_board, look_up_own_board};
use crate::domain::{
    CfdPoint, GoalOutcome, Item, Sprint, SprintSnapshot, SprintState, Status, Wording,
};
use crate::service::{aliases_for_board, flow};
use crate::store::{ItemFilter, ItemTiming, SprintFilter, Store};
use crate::tui::ui::padded;

pub fn run(args: ReportArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    match args.command {
        ReportCommand::Snapshot(args) => snapshot(args, ctx),
        ReportCommand::Burndown(args) => burndown(args, ctx),
        ReportCommand::Cfd(args) => cfd(args, ctx),
        ReportCommand::Velocity(args) => velocity(args, ctx),
        ReportCommand::Cycle(args) => cycle(args, ctx),
        ReportCommand::Aging(args) => aging(args, ctx),
        ReportCommand::Impediments(args) => impediments(args, ctx),
        ReportCommand::Flow(args) => flow(args, ctx),
    }
}

fn snapshot(args: ReportSnapshotArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let (mut store, board) = look_up_own_board(ctx)?;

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

fn burndown(args: ReportBurndownArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let (store, board) = look_up_board(ctx)?;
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

fn cfd(args: ReportBurndownArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let (store, board) = look_up_board(ctx)?;
    let sprint = select_sprint(&store, board.id, args.sprint.as_deref())?;
    let points = store.cfd_points(&sprint, ZonedDateTime::now().date())?;

    let output = match args.format {
        ReportFormat::Json => serde_json::to_string_pretty(&serde_json::json!({
            "sprint": sprint,
            "points": points,
        }))?,
        ReportFormat::Md => render_cfd(&sprint, &points),
    };

    write_output(&output, args.out.as_deref())
}

fn render_cfd(sprint: &Sprint, points: &[CfdPoint]) -> String {
    let mut out = format!("# CFD · {}\n\n", sprint.name);
    out.push_str(&format!(
        "{} → {} · {}\n\n",
        sprint.starts_on, sprint.ends_on, sprint.state
    ));

    if points.is_empty() {
        out.push_str("_No items in this sprint yet, or the sprint has not started._\n");
        return out;
    }

    out.push_str("| Day | Backlog | Ready | In Progress | Blocked | Review | Done |\n");
    out.push_str("|---|---:|---:|---:|---:|---:|---:|\n");
    for point in points {
        out.push_str(&format!("| {} |", point.day));
        for (_, count) in &point.counts {
            out.push_str(&format!(" {count} |"));
        }
        out.push('\n');
    }

    out.push_str(
        "\nFlow (B backlog · R ready · I in progress · X blocked · V review · D done):\n\n",
    );
    for point in points {
        let total: u32 = point.counts.iter().map(|(_, count)| *count).sum();
        let mut bar = String::new();
        for (status, count) in &point.counts {
            let width = if total == 0 {
                0
            } else {
                (*count as usize * 40) / total as usize
            };
            bar.extend(std::iter::repeat_n(status_glyph(*status), width));
        }
        let used = bar.chars().count().min(40);
        bar.push_str(&"-".repeat(40 - used));
        out.push_str(&format!("{}  {bar}\n", point.day));
    }
    out
}

fn status_glyph(status: Status) -> char {
    match status {
        Status::Backlog => 'B',
        Status::Ready => 'R',
        Status::InProgress => 'I',
        Status::Blocked => 'X',
        Status::Review => 'V',
        Status::Done => 'D',
        Status::Cancelled => '?',
    }
}

fn velocity(args: ReportVelocityArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let (store, board) = look_up_board(ctx)?;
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

fn cycle(args: ReportCycleArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let (store, board) = look_up_board(ctx)?;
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

fn board_items(store: &Store, board_id: i64, include_archived: bool) -> anyhow::Result<Vec<Item>> {
    Ok(store.list_items(
        board_id,
        ItemFilter {
            status: None,
            sprint: SprintFilter::All,
            include_archived,
        },
    )?)
}

fn aging(args: ReportAgingArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    if args.hours < 1 {
        return Err(anyhow!(
            "--hours must be a whole number of at least 1, got {}",
            args.hours
        ));
    }
    let (store, board) = look_up_board(ctx)?;
    let items = board_items(&store, board.id, false)?;
    let events = store.events_for_board(board.id)?;
    let mut aging = flow::wip_aging(&items, &events, Timestamp::now(), args.hours);
    if args.stale {
        aging.retain(|item| item.stale);
    }
    let output = match args.format {
        ReportFormat::Json => serde_json::to_string_pretty(&serde_json::json!({
            "threshold_hours": args.hours,
            "items": aging,
        }))?,
        ReportFormat::Md => render_aging(&aging, args.hours),
    };
    write_output(&output, args.out.as_deref())
}

fn render_aging(aging: &[flow::AgingItem], threshold: i64) -> String {
    let mut out = String::from("# WIP aging\n\n");
    if aging.is_empty() {
        out.push_str("_Nothing in progress, blocked or in review._\n");
        return out;
    }
    let stale = aging.iter().filter(|item| item.stale).count();
    out.push_str(&format!(
        "{} in-flight item(s); {stale} older than {}.\n\n",
        aging.len(),
        flow::format_age(threshold)
    ));
    out.push_str("| Item | Status | Age | Since | Agent |\n|---|---|---:|---|---|\n");
    for item in aging {
        out.push_str(&format!(
            "| {}{} {} | {} | {} | {} | {} |\n",
            if item.stale { "⚠ " } else { "" },
            item.key,
            item.title,
            item.status.label(),
            flow::format_age(item.age_hours),
            item.since.get(..16).unwrap_or(&item.since),
            item.agent.as_deref().unwrap_or("-"),
        ));
    }
    out
}

fn impediments(args: ReportImpedimentsArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let (store, board) = look_up_board(ctx)?;
    let sprint = match args.sprint.as_deref() {
        Some(name) => Some(
            store
                .sprint_by_name(board.id, name)?
                .ok_or_else(|| anyhow!("sprint not found: {name}"))?,
        ),
        None => None,
    };
    let items = board_items(&store, board.id, true)?;
    let events = store.events_for_board(board.id)?;
    let bounds = sprint
        .as_ref()
        .and_then(|sprint| sprint.utc_bounds(&jiff::tz::TimeZone::system()));
    let found = flow::impediments(
        &items,
        &events,
        Timestamp::now(),
        bounds.as_ref().map(|(since, _)| since.as_str()),
        bounds.as_ref().map(|(_, until)| until.as_str()),
    );
    let title = sprint
        .as_ref()
        .map(|sprint| sprint.name.clone())
        .unwrap_or_else(|| board.slug.clone());
    let output = match args.format {
        ReportFormat::Json => serde_json::to_string_pretty(&serde_json::json!({
            "scope": title,
            "impediments": found,
        }))?,
        ReportFormat::Md => flow::render_impediments_markdown(&title, &found),
    };
    write_output(&output, args.out.as_deref())
}

fn flow(args: ReportFlowArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let (store, board) = look_up_board(ctx)?;
    let sprint = select_sprint(&store, board.id, args.sprint.as_deref())?;
    let aliases = aliases_for_board(&store, ctx.config)?;
    let report = flow::build_flow_report(&store, &board, &sprint, &aliases)?;

    let output = match args.format {
        ReportFormat::Json => serde_json::to_string_pretty(&serde_json::json!({
            "sprint": sprint,
            "items": &report.items,
            "summary": &report.summary,
            "machines": &report.machines,
            "merge_capacity": &report.merge_capacity,
        }))?,
        ReportFormat::Md => render_flow(&sprint, &report),
    };
    write_output(&output, args.out.as_deref())
}

fn render_flow(sprint: &Sprint, report: &flow::FlowReport) -> String {
    let mut out = format!("# Flow · {}\n\n", sprint.name);
    out.push_str(&format!(
        "{} → {} · {}\n\n",
        sprint.starts_on, sprint.ends_on, sprint.state
    ));

    out.push_str("## Items\n\n");
    if report.items.is_empty() {
        out.push_str("_No completed items in this sprint._\n\n");
    } else {
        out.push_str(
            "| Item | Development | Review & rework | Merge & queue | Total | Reworks | Machine | Points |\n",
        );
        out.push_str("|---|---:|---:|---:|---:|---:|---|---:|\n");
        for item in &report.items {
            out.push_str(&format!(
                "| {} | {} | {} | {} | {} | {} | {} | {} |\n",
                item.key,
                format_flow_minutes(item.development_minutes),
                format_flow_minutes(item.review_minutes),
                format_flow_minutes(item.merge_minutes),
                format_flow_minutes(item.total_minutes),
                item.reworks,
                show_machine(&item.machine, &item.machine_alias),
                item.points
                    .map(|points| points.to_string())
                    .unwrap_or_else(|| "-".to_string()),
            ));
        }
        out.push('\n');
    }

    out.push_str("## Summary\n\n");
    out.push_str("| Stage | Median | Average | Longest |\n");
    out.push_str("|---|---:|---:|---:|\n");
    for (label, stats) in [
        ("Development", &report.summary.development),
        ("Review & rework", &report.summary.review),
        ("Merge & queue", &report.summary.merge),
        ("Total", &report.summary.total),
    ] {
        out.push_str(&format!(
            "| {label} | {} | {} | {} |\n",
            format_flow_minutes(stats.median_minutes),
            format_flow_minutes(stats.average_minutes),
            longest_cell(stats),
        ));
    }

    out.push_str("\n## By machine\n\n");
    if report.machines.is_empty() {
        out.push_str("_No completed items._\n");
    } else {
        out.push_str(
            "| Machine | Done | Development | Review & rework | Merge & queue | Total |\n",
        );
        out.push_str("|---|---:|---|---|---|---|\n");
        for machine in &report.machines {
            let summary = &machine.summary;
            out.push_str(&format!(
                "| {} | {} | {} | {} | {} | {} |\n",
                show_machine(&machine.machine, &machine.machine_alias),
                summary.completed,
                flow_stats_cell(&summary.development),
                flow_stats_cell(&summary.review),
                flow_stats_cell(&summary.merge),
                flow_stats_cell(&summary.total),
            ));
        }
        out.push_str(
            "\nEach stage cell is median / average / longest with the longest item; `-` when no item had the stage.\n",
        );
    }

    let capacity = &report.merge_capacity;
    out.push_str("\n## Merge capacity\n\n");
    out.push_str(&format!("- Merges: {}\n", capacity.merges));
    out.push_str(&format!(
        "- Consecutive merges measured while another item waited: {}\n",
        capacity.gaps
    ));
    out.push_str(&format!(
        "- Average gap between merges: {}\n",
        capacity
            .average_gap_minutes
            .map(|minutes| flow::duration(minutes.round() as i64, Wording::ENGLISH))
            .unwrap_or_else(|| "-".to_string())
    ));
    out.push_str(&format!(
        "- Merges per hour: {}\n",
        capacity
            .merges_per_hour
            .map(|rate| format!("{rate:.1}"))
            .unwrap_or_else(|| "-".to_string())
    ));
    out.push_str(&format!(
        "- Average items in progress during that time: {}\n",
        capacity
            .average_in_progress
            .map(|count| format!("{count:.1}"))
            .unwrap_or_else(|| "-".to_string())
    ));
    out
}

fn format_flow_minutes(minutes: Option<i64>) -> String {
    match minutes {
        Some(minutes) => flow::duration(minutes, Wording::ENGLISH),
        None => "-".to_string(),
    }
}

fn flow_stats_cell(stats: &flow::FlowStageStats) -> String {
    format!(
        "{} / {} / {}",
        format_flow_minutes(stats.median_minutes),
        format_flow_minutes(stats.average_minutes),
        longest_cell(stats),
    )
}

fn longest_cell(stats: &flow::FlowStageStats) -> String {
    match (stats.longest_minutes, stats.longest_key.as_deref()) {
        (Some(minutes), Some(key)) => {
            format!("{} ({key})", flow::duration(minutes, Wording::ENGLISH))
        }
        (Some(minutes), None) => flow::duration(minutes, Wording::ENGLISH),
        (None, _) => "-".to_string(),
    }
}

fn show_machine(machine: &Option<String>, alias: &Option<String>) -> String {
    alias
        .clone()
        .or_else(|| machine.clone())
        .unwrap_or_else(|| "-".to_string())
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
    out.push_str(
        "| Sprint | Start | End | Committed | Done | Completion | Scope change | Goal |\n",
    );
    out.push_str("|---|---|---|---:|---:|---:|---:|---|\n");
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
        let goal = match (sprint.goal_met, &sprint.goal) {
            (Some(outcome), _) => outcome.label().to_string(),
            (None, Some(_)) => "not recorded".to_string(),
            (None, None) => "-".to_string(),
        };
        let scope = match (sprint.scope_added_points, sprint.scope_removed_points) {
            (None, None) => "-".to_string(),
            (added, removed) => format!("+{} / -{}", added.unwrap_or(0), removed.unwrap_or(0)),
        };
        out.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} |\n",
            sprint.name, sprint.starts_on, sprint.ends_on, committed, done, completion, scope, goal
        ));
    }
    out.push_str("\nDone:\n\n");
    let max = sprints
        .iter()
        .map(|sprint| sprint.velocity_points.unwrap_or(0))
        .max()
        .unwrap_or(0)
        .max(1);
    for sprint in sprints {
        let done = sprint.velocity_points.unwrap_or(0);
        let width = usize::try_from(u64::from(done) * 40 / u64::from(max)).unwrap_or(40);
        let bar = format!("{}{}", "#".repeat(width), "-".repeat(40 - width));
        let name = padded(&sprint.name, 24);
        out.push_str(&format!("{name} {done:>3}  {bar}\n"));
    }

    if let Some(average) = done_total.checked_div(counted) {
        out.push_str(&format!(
            "\nAverage velocity: {average} points over {counted} sprint(s).\n"
        ));
    }
    out.push_str(
        "Committed is the final scope at close; *Scope change* is work added (+) or returned to \
         the backlog (-) after the sprint's first day.\n",
    );
    let recorded: Vec<_> = sprints
        .iter()
        .filter_map(|sprint| sprint.goal_met)
        .collect();
    if !recorded.is_empty() {
        let met = recorded
            .iter()
            .filter(|outcome| **outcome == GoalOutcome::Yes)
            .count();
        out.push_str(&format!(
            "Sprint Goal met in {met} of {} sprint(s) with a recorded outcome.\n",
            recorded.len()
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

    out.push_str("| Day | Remaining | Done | Scope |\n");
    out.push_str("|---|---:|---:|---:|\n");
    for snapshot in snapshots {
        out.push_str(&format!(
            "| {} | {} | {} | {} |\n",
            snapshot.day,
            snapshot.remaining_points,
            snapshot.done_points,
            snapshot.remaining_points + snapshot.done_points
        ));
    }

    out.push_str("\nRemaining:\n\n");
    let ideal_total = sprint.ideal_burndown_total(snapshots).unwrap_or(0);
    let max = snapshots
        .iter()
        .map(|snapshot| snapshot.remaining_points)
        .max()
        .unwrap_or(0)
        .max(ideal_total)
        .max(1);
    for snapshot in snapshots {
        let width = usize::try_from(u64::from(snapshot.remaining_points) * 40 / u64::from(max))
            .unwrap_or(40);
        let mut bar: Vec<char> = (0..40)
            .map(|index| if index < width { '#' } else { '-' })
            .collect();
        // Mark where the ideal line sits so the reader can see at a glance
        // whether the sprint is ahead of or behind schedule.
        if ideal_total > 0
            && let Some(ideal) = sprint.ideal_remaining(&snapshot.day, ideal_total)
        {
            let column = (ideal * 40.0 / f64::from(max)).round() as usize;
            bar[column.min(39)] = '|';
        }
        out.push_str(&format!(
            "{}  {:>3}  {}\n",
            snapshot.day,
            snapshot.remaining_points,
            bar.into_iter().collect::<String>()
        ));
    }

    // Burnup: done work climbing toward the scope line. A rising scope line
    // is work added mid-sprint, not slower delivery.
    out.push_str("\nBurnup (= done, + scope):\n\n");
    let scope_max = snapshots
        .iter()
        .map(|snapshot| snapshot.remaining_points + snapshot.done_points)
        .max()
        .unwrap_or(0)
        .max(1);
    for snapshot in snapshots {
        let scope = snapshot.remaining_points + snapshot.done_points;
        let done = usize::try_from(u64::from(snapshot.done_points) * 40 / u64::from(scope_max))
            .unwrap_or(40);
        let scope_column =
            usize::try_from(u64::from(scope) * 40 / u64::from(scope_max)).unwrap_or(40);
        let bar: String = (0..40)
            .map(|index| {
                if index < done {
                    '='
                } else if scope_column > 0 && index == scope_column - 1 {
                    '+'
                } else {
                    ' '
                }
            })
            .collect();
        out.push_str(&format!(
            "{}  {:>3}/{:<3} |{}|\n",
            snapshot.day, snapshot.done_points, scope, bar
        ));
    }
    if let (Some(first), Some(last)) = (snapshots.first(), snapshots.last()) {
        let first_scope = first.remaining_points + first.done_points;
        let last_scope = last.remaining_points + last.done_points;
        if last_scope != first_scope {
            out.push_str(&format!(
                "\nScope changed by {:+} points since {}.\n",
                i64::from(last_scope) - i64::from(first_scope),
                first.day
            ));
        }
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
            goal_met: None,
            goal_note: None,
            goal_progress: None,
            cancel_reason: None,
            scope_added_points: None,
            scope_removed_points: None,
            review_held_at: None,
            retro_held_at: None,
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
        let bars = markdown.split("Remaining:").nth(1).expect("bars section");
        assert!(bars.contains('|'), "ideal-line marker missing: {markdown}");
    }

    #[test]
    fn ideal_line_drops_from_total_to_zero() {
        let sprint = sprint();
        assert_eq!(sprint.ideal_remaining("2026-12-01", 10), Some(10.0));
        assert_eq!(sprint.ideal_remaining("2026-12-14", 10), Some(0.0));
        let middle = sprint.ideal_remaining("2026-12-07", 13).expect("ideal");
        assert!((middle - 7.0).abs() < 1e-9, "middle: {middle}");
    }

    #[test]
    fn ideal_total_prefers_capacity_over_first_snapshot() {
        let mut sprint = sprint();
        sprint.capacity_points = Some(21);
        let snapshot = SprintSnapshot {
            sprint_id: 1,
            day: "2026-12-01".to_string(),
            remaining_points: 8,
            done_points: 0,
        };
        assert_eq!(
            sprint.ideal_burndown_total(std::slice::from_ref(&snapshot)),
            Some(21)
        );
        sprint.capacity_points = None;
        assert_eq!(sprint.ideal_burndown_total(&[snapshot]), Some(8));
    }

    #[test]
    fn renders_cfd_table_and_stacked_bars() {
        let points = vec![CfdPoint {
            day: "2026-12-01".to_string(),
            counts: vec![
                (Status::Backlog, 2),
                (Status::Ready, 1),
                (Status::InProgress, 1),
                (Status::Blocked, 0),
                (Status::Review, 0),
                (Status::Done, 0),
            ],
        }];
        let markdown = render_cfd(&sprint(), &points);
        assert!(markdown.contains("# CFD · sprint-1"));
        assert!(
            markdown.contains("| 2026-12-01 | 2 | 1 | 1 | 0 | 0 | 0 |"),
            "markdown: {markdown}"
        );
        assert!(markdown.contains("BBBB"), "markdown: {markdown}");
        assert!(markdown.contains("RRRR"), "markdown: {markdown}");
        assert!(markdown.contains("IIII"), "markdown: {markdown}");
    }

    #[test]
    fn explains_an_empty_cfd() {
        let markdown = render_cfd(&sprint(), &[]);
        assert!(markdown.contains("No items in this sprint yet"));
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
        assert!(markdown.contains("\nDone:"), "markdown: {markdown}");
        assert!(markdown.contains("#####"), "markdown: {markdown}");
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
