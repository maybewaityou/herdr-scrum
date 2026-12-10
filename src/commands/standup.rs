use std::collections::{HashMap, HashSet};

use anyhow::{Context, anyhow};
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use serde::Serialize;

use crate::cli::StandupArgs;
use crate::commands::context::resolve_board;
use crate::domain::{BlockedBy, Item, Status};
use crate::herdr::Herdr;
use crate::store::{ItemFilter, SprintFilter, Store};

#[derive(Debug, Serialize)]
struct StandupItem {
    key: String,
    title: String,
    status: Status,
    points: Option<u32>,
    agent: Option<String>,
    agent_status: Option<String>,
    note: Option<String>,
}

#[derive(Debug, Serialize)]
struct StandupReport {
    generated_at: String,
    since: String,
    yesterday: Vec<StandupItem>,
    today: Vec<StandupItem>,
    blockers: Vec<StandupItem>,
}

pub fn run(args: StandupArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;

    let now = Utc::now();
    let cutoff = match args.since.as_deref() {
        Some(value) => parse_cutoff(value, now)?,
        None => now - Duration::hours(24),
    };

    let items = store.list_items(
        board.id,
        ItemFilter {
            status: None,
            sprint: SprintFilter::All,
        },
    )?;
    let events = store.events_for_board(board.id)?;
    let agent_status = agent_status_by_pane();
    let item_by_id: HashMap<i64, &Item> = items.iter().map(|item| (item.id, item)).collect();

    let mut yesterday_ids = HashSet::new();
    for item_events in events.values() {
        for event in item_events {
            if !in_window(&event.at, cutoff) {
                continue;
            }
            if matches!(event.to_status, Some(Status::Review | Status::Done)) {
                yesterday_ids.insert(event.item_id);
            }
        }
    }

    let mut yesterday = yesterday_ids
        .iter()
        .filter_map(|id| {
            item_by_id
                .get(id)
                .map(|item| standup_item(item, &agent_status, None))
        })
        .collect::<Vec<_>>();
    yesterday.sort_by(|a, b| a.key.cmp(&b.key));

    let mut today = items
        .iter()
        .filter(|item| item.status == Status::InProgress)
        .map(|item| standup_item(item, &agent_status, None))
        .collect::<Vec<_>>();
    today.sort_by(|a, b| a.key.cmp(&b.key));

    let mut blockers = items
        .iter()
        .filter(|item| item.status == Status::Blocked)
        .map(|item| {
            let note = match item.blocked_by {
                Some(BlockedBy::Human) => Some("blocked by human".to_string()),
                Some(BlockedBy::Agent) => Some("blocked by agent".to_string()),
                None => None,
            };
            standup_item(item, &agent_status, note)
        })
        .collect::<Vec<_>>();
    blockers.sort_by(|a, b| a.key.cmp(&b.key));

    let report = StandupReport {
        generated_at: now.to_rfc3339_opts(SecondsFormat::Secs, true),
        since: cutoff.to_rfc3339_opts(SecondsFormat::Secs, true),
        yesterday,
        today,
        blockers,
    };

    if args.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }

    let markdown = render_markdown(&report);
    println!("{markdown}");
    if let Some(path) = args.out.as_deref() {
        std::fs::write(path, &markdown).with_context(|| format!("write {path}"))?;
        println!("wrote {path}");
    }

    Ok(())
}

fn parse_cutoff(value: &str, now: DateTime<Utc>) -> anyhow::Result<DateTime<Utc>> {
    let value = value.trim();
    if let Ok(timestamp) = DateTime::parse_from_rfc3339(value) {
        return Ok(timestamp.with_timezone(&Utc));
    }

    let (number, unit) = value.split_at(value.len().saturating_sub(1));
    let amount: i64 = number
        .parse()
        .map_err(|_| anyhow!("invalid --since: {value} (use 24h, 7d, 90m or RFC3339)"))?;
    let duration = match unit {
        "m" => Duration::minutes(amount),
        "h" => Duration::hours(amount),
        "d" => Duration::days(amount),
        _ => {
            return Err(anyhow!(
                "invalid --since: {value} (use 24h, 7d, 90m or RFC3339)"
            ));
        }
    };

    Ok(now - duration)
}

fn in_window(at: &str, cutoff: DateTime<Utc>) -> bool {
    DateTime::parse_from_rfc3339(at)
        .map(|timestamp| timestamp.with_timezone(&Utc) >= cutoff)
        .unwrap_or(false)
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

fn standup_item(
    item: &Item,
    agent_status: &HashMap<String, String>,
    note: Option<String>,
) -> StandupItem {
    StandupItem {
        key: item.key.clone(),
        title: item.title.clone(),
        status: item.status,
        points: item.points,
        agent: item.agent_name.clone(),
        agent_status: item
            .pane_id
            .as_ref()
            .and_then(|pane_id| agent_status.get(pane_id))
            .cloned(),
        note,
    }
}

fn render_markdown(report: &StandupReport) -> String {
    let mut out = String::new();
    let date = report
        .generated_at
        .get(..10)
        .unwrap_or(&report.generated_at);
    out.push_str(&format!("# Standup — {date}\n\n"));
    out.push_str(&format!("Since: {}\n\n", report.since));

    section(&mut out, "Yesterday", &report.yesterday);
    section(&mut out, "Today", &report.today);
    section(&mut out, "Blockers", &report.blockers);

    out
}

fn section(out: &mut String, title: &str, items: &[StandupItem]) {
    out.push_str(&format!("## {title}\n\n"));
    if items.is_empty() {
        out.push_str("_None._\n\n");
        return;
    }

    for item in items {
        let points = item
            .points
            .map(|points| format!(" · {points}pt"))
            .unwrap_or_default();
        let agent = match (&item.agent, &item.agent_status) {
            (Some(agent), Some(status)) => format!(" · {agent}:{status}"),
            (Some(agent), None) => format!(" · {agent}"),
            _ => String::new(),
        };
        let note = item
            .note
            .as_ref()
            .map(|note| format!(" — {note}"))
            .unwrap_or_default();
        out.push_str(&format!(
            "- **{}** {} — {}{}{}{}\n",
            item.key,
            item.title,
            item.status.label(),
            points,
            agent,
            note
        ));
    }
    out.push('\n');
}
