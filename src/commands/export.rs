use std::collections::BTreeMap;

use anyhow::Context;

use crate::cli::{ExportArgs, ExportFormat};
use crate::commands::context::resolve_board;
use crate::domain::{Board, Item, Sprint, Status};
use crate::store::{ItemFilter, SprintFilter, Store};

pub fn run(args: ExportArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let sprint = store.current_sprint(board.id)?;
    let sprints = store.list_sprints(board.id)?;
    let items = store.list_items(
        board.id,
        ItemFilter {
            status: None,
            sprint: SprintFilter::All,
            include_archived: false,
        },
    )?;

    if args.include_events && !matches!(args.format, ExportFormat::Json) {
        eprintln!("warning: --include-events only applies to --format json");
    }

    let output = match args.format {
        ExportFormat::Json => {
            let events = if args.include_events {
                let by_id = store.events_for_board(board.id)?;
                Some(
                    items
                        .iter()
                        .map(|item| {
                            (
                                item.key.clone(),
                                by_id.get(&item.id).cloned().unwrap_or_default(),
                            )
                        })
                        .collect::<BTreeMap<_, _>>(),
                )
            } else {
                None
            };
            let mut payload = serde_json::json!({
                "board": board,
                "sprint": sprint,
                "items": items,
            });
            if let Some(events) = events {
                payload["events"] = serde_json::to_value(events)?;
            }
            serde_json::to_string_pretty(&payload)?
        }
        ExportFormat::Md => render_markdown(&board, sprint.as_ref(), &items),
        ExportFormat::Csv => render_csv(&items, &sprints),
        ExportFormat::Html => render_html(&board, &items, &sprints),
    };

    println!("{output}");
    if let Some(path) = args.out.as_deref() {
        std::fs::write(path, &output).with_context(|| format!("write {path}"))?;
        println!("wrote {path}");
    }

    Ok(())
}

fn sprint_name(id: Option<i64>, sprints: &[Sprint]) -> String {
    id.and_then(|id| {
        sprints
            .iter()
            .find(|sprint| sprint.id == id)
            .map(|sprint| sprint.name.clone())
    })
    .unwrap_or_else(|| "backlog".to_string())
}

fn render_csv(items: &[Item], sprints: &[Sprint]) -> String {
    let parent_keys: BTreeMap<i64, &str> = items
        .iter()
        .map(|item| (item.id, item.key.as_str()))
        .collect();

    let mut out = String::from(
        "key,kind,title,status,priority,points,sprint,labels,external_ref,parent,due_on,estimate_minutes,spent_minutes\n",
    );
    for item in items {
        let parent = item
            .parent_id
            .and_then(|id| parent_keys.get(&id).copied())
            .unwrap_or("");
        let row = [
            item.key.as_str(),
            item.kind.as_str(),
            item.title.as_str(),
            item.status.as_str(),
            &item.priority.to_string(),
            &item
                .points
                .map(|points| points.to_string())
                .unwrap_or_default(),
            &sprint_name(item.sprint_id, sprints),
            &item.labels.join(";"),
            item.external_ref.as_deref().unwrap_or(""),
            parent,
            item.due_on.as_deref().unwrap_or(""),
            &item
                .estimate_minutes
                .map(|minutes| minutes.to_string())
                .unwrap_or_default(),
            &item
                .spent_minutes
                .map(|minutes| minutes.to_string())
                .unwrap_or_default(),
        ];
        out.push_str(
            &row.iter()
                .map(|value| csv_field(value))
                .collect::<Vec<_>>()
                .join(","),
        );
        out.push('\n');
    }
    out
}

fn csv_field(value: &str) -> String {
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

fn render_html(board: &Board, items: &[Item], sprints: &[Sprint]) -> String {
    let parent_keys: BTreeMap<i64, &str> = items
        .iter()
        .map(|item| (item.id, item.key.as_str()))
        .collect();
    let mut out = String::from(
        "<!doctype html>\n<html><head><meta charset=\"utf-8\">\
         <title>Board</title>\
         <style>body{font-family:system-ui,sans-serif;margin:2rem;}\
         table{border-collapse:collapse;width:100%;}\
         th,td{border:1px solid #ccc;padding:.35rem .5rem;text-align:left;}\
         th{background:#f3f4f6;}</style></head><body>",
    );
    out.push_str(&format!("<h1>{}</h1>", html_field(&board.name)));
    out.push_str(
        "<table><thead><tr><th>Key</th><th>Kind</th><th>Title</th><th>Status</th>\
         <th>Priority</th><th>Points</th><th>Sprint</th><th>Labels</th>\
         <th>External</th><th>Parent</th><th>Due</th></tr></thead><tbody>\n",
    );
    for item in items {
        let parent = item
            .parent_id
            .and_then(|id| parent_keys.get(&id).copied())
            .unwrap_or("");
        out.push_str(&format!(
            "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td>\
             <td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>\n",
            html_field(&item.key),
            html_field(item.kind.as_str()),
            html_field(&item.title),
            html_field(item.status.label()),
            item.priority,
            item.points
                .map(|points| points.to_string())
                .unwrap_or_default(),
            html_field(&sprint_name(item.sprint_id, sprints)),
            html_field(&item.labels.join(", ")),
            html_field(item.external_ref.as_deref().unwrap_or("")),
            html_field(parent),
            html_field(item.due_on.as_deref().unwrap_or("")),
        ));
    }
    out.push_str("</tbody></table>\n</body></html>\n");
    out
}

fn html_field(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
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
