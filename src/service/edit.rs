use std::path::Path;
use std::process::Command;
use std::str::FromStr;

use anyhow::{Context, anyhow};

use crate::domain::{Board, Item, ItemKind};
use crate::store::{ItemEdit, Store};

pub fn edit_item_interactive(store: &mut Store, board: &Board, key: &str) -> anyhow::Result<Item> {
    let item = store
        .get_item(board.id, key)?
        .ok_or_else(|| anyhow!("item not found: {key}"))?;

    let template = render_template(&item);
    let path = std::env::temp_dir().join(format!(
        "herdr-scrum-{}-{}.md",
        item.key,
        std::process::id()
    ));
    std::fs::write(&path, template).with_context(|| format!("write {}", path.display()))?;

    let editor = editor_command();
    let status = run_editor(&editor, &path)?;
    let text = std::fs::read_to_string(&path).ok();
    let _ = std::fs::remove_file(&path);

    if !status.success() {
        return Err(anyhow!("editor exited with {status}"));
    }

    let text = text.ok_or_else(|| anyhow!("cannot read the edited file"))?;
    let edit = parse_template(&text)?;
    Ok(store.update_item(board.id, key, &edit)?)
}

pub fn edit_text_interactive(initial: &str) -> anyhow::Result<String> {
    let path = std::env::temp_dir().join(format!("herdr-scrum-text-{}.md", std::process::id()));
    std::fs::write(&path, initial).with_context(|| format!("write {}", path.display()))?;

    let editor = editor_command();
    let status = run_editor(&editor, &path)?;
    let text = std::fs::read_to_string(&path).ok();
    let _ = std::fs::remove_file(&path);

    if !status.success() {
        return Err(anyhow!("editor exited with {status}"));
    }

    let text = text.ok_or_else(|| anyhow!("cannot read the edited file"))?;
    Ok(text.trim().to_string())
}

pub fn render_template(item: &Item) -> String {
    let points = item
        .points
        .map(|points| points.to_string())
        .unwrap_or_default();
    let description = item.description.as_deref().unwrap_or("");
    let acceptance = item.acceptance.as_deref().unwrap_or("");

    format!(
        "title: {title}\n\
         kind: {kind}\n\
         priority: {priority}\n\
         points: {points}\n\
         labels: {labels}\n\
         external_ref: {external_ref}\n\
         due_on: {due_on}\n\
         estimate_minutes: {estimate_minutes}\n\
         spent_minutes: {spent_minutes}\n\
         \n\
         # Description\n\
         {description}\n\
         \n\
         # Acceptance\n\
         {acceptance}\n",
        title = item.title,
        kind = item.kind.as_str(),
        priority = item.priority,
        points = points,
        labels = item.labels.join(", "),
        external_ref = item.external_ref.as_deref().unwrap_or(""),
        due_on = item.due_on.as_deref().unwrap_or(""),
        estimate_minutes = item
            .estimate_minutes
            .map(|minutes| minutes.to_string())
            .unwrap_or_default(),
        spent_minutes = item
            .spent_minutes
            .map(|minutes| minutes.to_string())
            .unwrap_or_default(),
        description = description,
        acceptance = acceptance,
    )
}

pub fn parse_template(text: &str) -> anyhow::Result<ItemEdit> {
    let mut title = None;
    let mut kind = None;
    let mut priority = None;
    let mut points = None;
    let mut labels = Vec::new();
    let mut external_ref = None;
    let mut due_on = None;
    let mut estimate_minutes = None;
    let mut spent_minutes = None;
    let mut section = Section::Header;
    let mut description = Vec::new();
    let mut acceptance = Vec::new();

    for line in text.lines() {
        let trimmed = line.trim();

        if trimmed.eq_ignore_ascii_case("# description") {
            section = Section::Description;
            continue;
        }
        if trimmed.eq_ignore_ascii_case("# acceptance") {
            section = Section::Acceptance;
            continue;
        }

        match section {
            Section::Header => {
                let Some((name, value)) = trimmed.split_once(':') else {
                    continue;
                };
                let name = name.trim().to_ascii_lowercase();
                let value = value.trim();

                match name.as_str() {
                    "title" => title = Some(value.to_string()),
                    "kind" => {
                        kind = Some(
                            ItemKind::from_str(value)
                                .map_err(|_| anyhow!("unknown kind: {value}"))?,
                        );
                    }
                    "priority" => {
                        priority = Some(
                            value
                                .parse::<u8>()
                                .map_err(|_| anyhow!("invalid priority: {value}"))?,
                        );
                    }
                    "points" => {
                        points = if value.is_empty() || value == "-" {
                            None
                        } else {
                            Some(
                                value
                                    .parse::<u32>()
                                    .map_err(|_| anyhow!("invalid points: {value}"))?,
                            )
                        };
                    }
                    "labels" => {
                        labels = value
                            .split(',')
                            .map(str::trim)
                            .filter(|label| !label.is_empty())
                            .map(str::to_string)
                            .collect();
                    }
                    "external_ref" => {
                        external_ref = if value.is_empty() {
                            None
                        } else {
                            Some(value.to_string())
                        };
                    }
                    "due_on" => {
                        due_on = if value.is_empty() || value == "-" {
                            None
                        } else {
                            Some(value.to_string())
                        };
                    }
                    "estimate_minutes" => {
                        estimate_minutes = if value.is_empty() || value == "-" {
                            None
                        } else {
                            Some(
                                value
                                    .parse::<u32>()
                                    .map_err(|_| anyhow!("invalid estimate_minutes: {value}"))?,
                            )
                        };
                    }
                    "spent_minutes" => {
                        spent_minutes = if value.is_empty() || value == "-" {
                            None
                        } else {
                            Some(
                                value
                                    .parse::<u32>()
                                    .map_err(|_| anyhow!("invalid spent_minutes: {value}"))?,
                            )
                        };
                    }
                    _ => {}
                }
            }
            Section::Description => description.push(line),
            Section::Acceptance => acceptance.push(line),
        }
    }

    Ok(ItemEdit {
        title: title.ok_or_else(|| anyhow!("missing title"))?,
        kind: kind.unwrap_or(ItemKind::Task),
        priority: priority.unwrap_or(3),
        points,
        description: section_text(&description),
        acceptance: section_text(&acceptance),
        labels,
        external_ref,
        due_on: Some(due_on),
        estimate_minutes: Some(estimate_minutes),
        spent_minutes: Some(spent_minutes),
    })
}

fn section_text(lines: &[&str]) -> Option<String> {
    let text = lines.join("\n").trim().to_string();
    if text.is_empty() { None } else { Some(text) }
}

fn editor_command() -> String {
    std::env::var("VISUAL")
        .or_else(|_| std::env::var("EDITOR"))
        .unwrap_or_else(|_| "vi".to_string())
}

fn run_editor(editor: &str, path: &Path) -> anyhow::Result<std::process::ExitStatus> {
    Command::new("sh")
        .arg("-c")
        .arg(format!("{editor} \"$1\""))
        .arg("sh")
        .arg(path)
        .status()
        .with_context(|| format!("run editor: {editor}"))
}

enum Section {
    Header,
    Description,
    Acceptance,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Item, Status};

    fn item() -> Item {
        Item {
            id: 1,
            board_id: 1,
            key: "S-1".to_string(),
            kind: ItemKind::Bug,
            title: "Fix login".to_string(),
            description: Some("Session expires.".to_string()),
            acceptance: Some("Stay signed in.".to_string()),
            status: Status::Ready,
            priority: 2,
            points: Some(3),
            sprint_id: None,
            workspace_id: None,
            pane_id: None,
            tab_id: None,
            agent_name: None,
            blocked_by: None,
            labels: vec!["auth".to_string(), "web".to_string()],
            external_ref: None,
            created_at: "2026-12-10T00:00:00Z".to_string(),
            updated_at: "2026-12-10T00:00:00Z".to_string(),
            completed_at: None,
            archived_at: None,
            rank: 0,
            parent_id: None,
            due_on: None,
            estimate_minutes: None,
            spent_minutes: None,
            awaiting_agent_work: false,
            base_branch: None,
            goal_item: false,
        }
    }

    #[test]
    fn template_round_trips() {
        let item = item();
        let edit = parse_template(&render_template(&item)).expect("parse");
        assert_eq!(edit.title, item.title);
        assert_eq!(edit.kind, item.kind);
        assert_eq!(edit.priority, item.priority);
        assert_eq!(edit.points, item.points);
        assert_eq!(edit.description, item.description);
        assert_eq!(edit.acceptance, item.acceptance);
        assert_eq!(edit.labels, item.labels);
    }

    #[test]
    fn parses_edited_text() {
        let text = "title: New title\nkind: spike\npriority: 1\npoints: 5\nlabels: a, b\n\n# Description\nLine one.\n\nLine two.\n\n# Acceptance\nDone.\n";
        let edit = parse_template(text).expect("parse");
        assert_eq!(edit.title, "New title");
        assert_eq!(edit.kind, ItemKind::Spike);
        assert_eq!(edit.priority, 1);
        assert_eq!(edit.points, Some(5));
        assert_eq!(edit.description.as_deref(), Some("Line one.\n\nLine two."));
        assert_eq!(edit.acceptance.as_deref(), Some("Done."));
        assert_eq!(edit.labels, vec!["a".to_string(), "b".to_string()]);
    }

    #[test]
    fn points_can_be_cleared() {
        let text = "title: t\npoints:\n";
        let edit = parse_template(text).expect("parse");
        assert_eq!(edit.points, None);
    }

    #[test]
    fn external_ref_round_trips_through_the_template() {
        let mut value = item();
        value.external_ref = Some("github:o/r#7".to_string());
        let rendered = render_template(&value);
        assert!(rendered.contains("external_ref: github:o/r#7"));
        let edit = parse_template(&rendered).expect("parse");
        assert_eq!(edit.external_ref.as_deref(), Some("github:o/r#7"));
    }
}
