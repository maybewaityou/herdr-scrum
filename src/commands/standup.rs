use std::collections::HashMap;

use anyhow::{Context, anyhow};
use jiff::{SignedDuration, Timestamp};

use crate::cli::StandupArgs;
use crate::commands::context::resolve_board;
use crate::herdr::Herdr;
use crate::service::{attach_sprint_goal, build_standup_report, render_standup_markdown};
use crate::store::{ItemFilter, SprintFilter, Store};

pub fn run(args: StandupArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;

    let now = Timestamp::now();
    let cutoff = match args.since.as_deref() {
        Some(value) => parse_cutoff(value, now)?,
        None => now.checked_sub(SignedDuration::from_hours(24))?,
    };

    let items = store.list_items(
        board.id,
        ItemFilter {
            status: None,
            sprint: SprintFilter::All,
            include_archived: false,
        },
    )?;
    let events = store.events_for_board(board.id)?;
    let agent_status = agent_status_by_pane();

    let mut report = build_standup_report(&items, &events, &agent_status, now, cutoff);
    let sprint = store.current_sprint(board.id)?;
    attach_sprint_goal(&mut report, sprint.as_ref(), &items, &agent_status);

    if args.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }

    let markdown = render_standup_markdown(&report);
    println!("{markdown}");
    if let Some(path) = args.out.as_deref() {
        std::fs::write(path, &markdown).with_context(|| format!("write {path}"))?;
        println!("wrote {path}");
    }

    Ok(())
}

fn parse_cutoff(value: &str, now: Timestamp) -> anyhow::Result<Timestamp> {
    let value = value.trim();
    if let Ok(timestamp) = value.parse::<Timestamp>() {
        return Ok(timestamp);
    }

    let (number, unit) = value.split_at(value.len().saturating_sub(1));
    let amount: i64 = number
        .parse()
        .map_err(|_| anyhow!("invalid --since: {value} (use 24h, 7d, 90m or RFC3339)"))?;
    let duration = match unit {
        "m" => SignedDuration::from_mins(amount),
        "h" => SignedDuration::from_hours(amount),
        "d" => {
            let hours = amount
                .checked_mul(24)
                .ok_or_else(|| anyhow!("invalid --since: {value}"))?;
            SignedDuration::from_hours(hours)
        }
        _ => {
            return Err(anyhow!(
                "invalid --since: {value} (use 24h, 7d, 90m or RFC3339)"
            ));
        }
    };

    Ok(now.checked_sub(duration)?)
}

fn agent_status_by_pane() -> HashMap<String, String> {
    Herdr::new()
        .agents()
        .map(|list| {
            list.agents
                .into_iter()
                .filter_map(|agent| {
                    let pane_id = agent.pane_id?;
                    let status = agent.agent_status?;
                    Some((pane_id, status))
                })
                .collect()
        })
        .unwrap_or_default()
}
