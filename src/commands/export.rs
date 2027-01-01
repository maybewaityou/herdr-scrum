//! `export`: the items of a board as Markdown, JSON, CSV or HTML.

use std::collections::BTreeMap;

use anyhow::Context;

use crate::cli::{ExportArgs, ExportFormat};
use crate::commands::context::{Ctx, look_up_board};
use crate::domain::{Board, Difficulty, Item, ShownItem, Sprint, Status};
use crate::store::{ItemFilter, SprintFilter};

pub fn run(args: ExportArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let (store, board) = look_up_board(ctx)?;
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
            let shown: Vec<ShownItem> = items.iter().map(ShownItem).collect();
            let mut payload = serde_json::json!({
                "board": board,
                "sprint": sprint,
                "items": shown,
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
        "key,kind,title,status,priority,points,sprint,labels,external_ref,parent,due_on,estimate_minutes,spent_minutes",
    );
    // At the end, so that no other column moves.
    let has_difficulty = has_difficulty(items);
    out.push_str(if has_difficulty {
        ",difficulty\n"
    } else {
        "\n"
    });
    for item in items {
        let parent = item
            .parent_id
            .and_then(|id| parent_keys.get(&id).copied())
            .unwrap_or("");
        let row = [
            item.key.as_str(),
            item.kind.as_str(),
            item.title.as_str(),
            item.column().as_str(),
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
        let difficulty = has_difficulty.then(|| difficulty_name(item));
        let row = row.into_iter().chain(difficulty).map(csv_field);
        out.push_str(&row.collect::<Vec<_>>().join(","));
        out.push('\n');
    }
    out
}

/// Whether an export has anything to say about how hard the items are. If not, it is as it was
/// before items had a difficulty.
fn has_difficulty(items: &[Item]) -> bool {
    items.iter().any(|item| item.difficulty.is_some())
}

fn difficulty_name(item: &Item) -> &'static str {
    item.difficulty.map_or("", Difficulty::as_str)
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
    let has_difficulty = has_difficulty(items);
    let heading = if has_difficulty {
        "<th>Difficulty</th>"
    } else {
        ""
    };
    out.push_str(&format!(
        "<table><thead><tr><th>Key</th><th>Kind</th><th>Title</th><th>Status</th>\
         <th>Priority</th><th>Points</th>{heading}<th>Sprint</th><th>Labels</th>\
         <th>External</th><th>Parent</th><th>Due</th></tr></thead><tbody>\n",
    ));
    for item in items {
        let parent = item
            .parent_id
            .and_then(|id| parent_keys.get(&id).copied())
            .unwrap_or("");
        let difficulty = has_difficulty.then(|| format!("<td>{}</td>", difficulty_name(item)));
        out.push_str(&format!(
            "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td>\
             <td>{}</td>{}<td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>\n",
            html_field(&item.key),
            html_field(item.kind.as_str()),
            html_field(&item.title),
            html_field(item.column().label()),
            item.priority,
            item.points
                .map(|points| points.to_string())
                .unwrap_or_default(),
            difficulty.unwrap_or_default(),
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
            .filter(|item| item.column() == status)
            .collect::<Vec<_>>();
        render_markdown_section(&mut out, status, &group);
    }

    // Cancelled items have a column of their own, shown only when there are any.
    let cancelled = items
        .iter()
        .filter(|item| item.column() == Status::Cancelled)
        .collect::<Vec<_>>();
    if !cancelled.is_empty() {
        render_markdown_section(&mut out, Status::Cancelled, &cancelled);
    }

    out
}

fn render_markdown_section(out: &mut String, status: Status, group: &[&Item]) {
    out.push_str(&format!("## {} ({})\n\n", status.label(), group.len()));

    if group.is_empty() {
        out.push_str("_None._\n\n");
        return;
    }

    for item in group {
        let points = item
            .points
            .map(|points| format!(" · {points}pt"))
            .unwrap_or_default();
        let difficulty = item
            .difficulty
            .map(|difficulty| format!(" · {difficulty}"))
            .unwrap_or_default();
        let agent = item
            .agent_name
            .as_ref()
            .map(|agent| format!(" · {agent}"))
            .unwrap_or_default();
        out.push_str(&format!(
            "- **{}** {} — P{}{}{}{}\n",
            item.key, item.title, item.priority, points, difficulty, agent
        ));
    }
    out.push('\n');
}
