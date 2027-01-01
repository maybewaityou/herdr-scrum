//! `standup`: what has happened on a board in the last 24 hours, or since another time.

use anyhow::{Context, anyhow};
use jiff::{SignedDuration, Timestamp};

use crate::cli::StandupArgs;
use crate::commands::context::{Ctx, look_up_board};
use crate::herdr::Herdr;
use crate::service::{
    agent_statuses, attach_sprint_goal, build_standup_report, machines_elsewhere,
    render_standup_markdown,
};
use crate::store::{ItemFilter, SprintFilter};

pub fn run(args: StandupArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let (store, board) = look_up_board(ctx)?;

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
    // Without Herdr, the report has no states of agents.
    let agents = Herdr::new().agents().map(|list| list.agents);
    let agent_status = agent_statuses(&store, &board, &agents.unwrap_or_default(), ctx.config)?;
    let machines = machines_elsewhere(&store, board.id)?;

    let mut report = build_standup_report(&items, &events, &agent_status, &machines, now, cutoff);
    let sprint = store.current_sprint(board.id)?;
    attach_sprint_goal(
        &mut report,
        sprint.as_ref(),
        &items,
        &agent_status,
        &machines,
    );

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
        if timestamp > now {
            return Err(anyhow!(
                "invalid --since: {value} is in the future \
                 (use 24h, 7d, 90m or an RFC3339 time before now)"
            ));
        }
        return Ok(timestamp);
    }

    let invalid = || anyhow!("invalid --since: {value} (use 24h, 7d, 90m or RFC3339)");
    let Some((at, unit)) = value.char_indices().next_back() else {
        return Err(invalid());
    };
    let number = &value[..at];
    let amount: i64 = number.parse().map_err(|_| invalid())?;
    if amount < 0 {
        return Err(anyhow!(
            "invalid --since: {value} is negative (use 24h, 7d, 90m or RFC3339)"
        ));
    }
    let duration = match unit {
        'm' => SignedDuration::from_mins(amount),
        'h' => SignedDuration::from_hours(amount),
        'd' => {
            let hours = amount.checked_mul(24).ok_or_else(invalid)?;
            SignedDuration::from_hours(hours)
        }
        _ => return Err(invalid()),
    };

    Ok(now.checked_sub(duration)?)
}
