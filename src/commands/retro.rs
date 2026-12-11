use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, anyhow, bail};

use crate::cli::{RetroArgs, RetroCommand, RetroWriteArgs};
use crate::commands::context::resolve_board;
use crate::domain::{GoalProgress, Item, Sprint, SprintSnapshot, SprintState, Status};
use crate::store::Store;

pub fn run(args: RetroArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    match args.command {
        RetroCommand::Write(args) => write(args, board_arg),
    }
}

fn write(args: RetroWriteArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let sprint = select_sprint(&store, board.id, args.sprint.as_deref())?;
    // Include archived items so the completed list matches the velocity that
    // `sprint close` recorded (archived Done items still count as delivered).
    let items = store.list_items_for_sprint(board.id, sprint.id, true)?;
    let snapshots = store.list_snapshots(sprint.id)?;
    let content = render_retro(&sprint, &items, &snapshots);

    let path = match args.out.as_deref() {
        Some(path) => PathBuf::from(path),
        None => {
            let root = board
                .repo_root
                .as_deref()
                .map(PathBuf::from)
                .filter(|path| path.is_dir())
                .ok_or_else(|| {
                    anyhow!("board {} has no repository root; pass --out", board.slug)
                })?;
            root.join("docs/retro")
                .join(format!("{}.md", file_stem(&sprint.name)))
        }
    };

    if path.exists() && !args.force {
        bail!(
            "{} already exists; pass --force to overwrite",
            path.display()
        );
    }
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    std::fs::write(&path, &content).with_context(|| format!("write {}", path.display()))?;

    if args.edit {
        if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
            bail!("--edit requires an interactive terminal; the file was written already");
        }
        open_editor(&path)?;
    }

    if args.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "path": path.display().to_string(),
                "sprint": sprint,
            }))?
        );
    } else {
        println!("wrote {}", path.display());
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

fn render_retro(sprint: &Sprint, items: &[Item], snapshots: &[SprintSnapshot]) -> String {
    let done: Vec<&Item> = items
        .iter()
        .filter(|item| item.status == Status::Done)
        .collect();
    let done_points: u32 = done.iter().filter_map(|item| item.points).sum();
    let remaining = snapshots.last().map(|snapshot| snapshot.remaining_points);

    let mut out = String::new();
    out.push_str(&format!("# Retrospective · {}\n\n", sprint.name));
    out.push_str(&format!(
        "- Dates: {} → {}\n",
        sprint.starts_on, sprint.ends_on
    ));
    out.push_str(&format!("- State: {}\n", sprint.state));
    if let Some(goal) = &sprint.goal {
        out.push_str(&format!("- Goal: {goal}\n"));
    }
    let progress = sprint
        .goal_progress
        .unwrap_or_else(|| GoalProgress::of(items));
    if progress.total > 0 {
        out.push_str(&format!(
            "- Goal items done: {}/{}\n",
            progress.done, progress.total
        ));
    }
    match sprint.goal_met {
        Some(outcome) => {
            let note = sprint
                .goal_note
                .as_deref()
                .map(|note| format!(" — {note}"))
                .unwrap_or_default();
            out.push_str(&format!("- Goal outcome: {}{note}\n", outcome.label()));
        }
        None if sprint.goal.is_some() && sprint.state == SprintState::Closed => {
            out.push_str("- Goal outcome: not recorded\n");
        }
        None => {}
    }
    if let Some(capacity) = sprint.capacity_points {
        out.push_str(&format!("- Capacity: {capacity} points\n"));
    }
    match sprint.committed_points {
        Some(points) => out.push_str(&format!("- Committed: {points} points\n")),
        None => out.push_str("- Committed: -\n"),
    }
    out.push_str(&format!(
        "- Velocity: {} points ({})\n",
        sprint.velocity_points.unwrap_or(done_points),
        done.len()
    ));
    if let Some(remaining) = remaining {
        out.push_str(&format!("- Remaining at close: {remaining} points\n"));
    }
    out.push_str("- Completed items:\n");
    if done.is_empty() {
        out.push_str("  - (none)\n");
    } else {
        for item in done {
            let points = item
                .points
                .map(|points| format!(" ({points} pts)"))
                .unwrap_or_default();
            out.push_str(&format!("  - {} {}{}\n", item.key, item.title, points));
        }
    }

    out.push_str(
        "\n## What went well\n\n-\n\
         \n## What to improve\n\n-\n\
         \n## Action items\n\n- [ ]\n",
    );
    out
}

fn file_stem(name: &str) -> String {
    let stem: String = name
        .trim()
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                character
            } else {
                '-'
            }
        })
        .collect();
    let stem = stem.trim_matches('-').to_string();
    if stem.is_empty() {
        "sprint".to_string()
    } else {
        stem
    }
}

fn open_editor(path: &Path) -> anyhow::Result<()> {
    let editor = std::env::var("VISUAL")
        .or_else(|_| std::env::var("EDITOR"))
        .unwrap_or_else(|_| "vi".to_string());
    let status = Command::new("sh")
        .arg("-c")
        .arg(format!("{editor} \"$1\""))
        .arg("sh")
        .arg(path)
        .status()
        .with_context(|| format!("run editor: {editor}"))?;
    if !status.success() {
        bail!("editor exited with {status}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{ItemKind, SprintState};

    fn sprint() -> Sprint {
        Sprint {
            id: 1,
            board_id: 1,
            name: "sprint-1".to_string(),
            goal: Some("ship it".to_string()),
            starts_on: "2026-12-01".to_string(),
            ends_on: "2026-12-14".to_string(),
            state: SprintState::Closed,
            velocity_points: Some(5),
            created_at: "2026-12-01T00:00:00Z".to_string(),
            closed_at: Some("2026-12-14T00:00:00Z".to_string()),
            requirements_path: None,
            capacity_points: Some(20),
            committed_points: Some(8),
            goal_met: None,
            goal_note: None,
            goal_progress: None,
        }
    }

    fn item() -> Item {
        Item {
            id: 1,
            board_id: 1,
            key: "S-1".to_string(),
            kind: ItemKind::Task,
            title: "finished work".to_string(),
            description: None,
            acceptance: None,
            status: Status::Done,
            priority: 3,
            points: Some(5),
            sprint_id: Some(1),
            workspace_id: None,
            pane_id: None,
            tab_id: None,
            agent_name: None,
            blocked_by: None,
            labels: Vec::new(),
            external_ref: None,
            created_at: "2026-12-01T00:00:00Z".to_string(),
            updated_at: "2026-12-02T00:00:00Z".to_string(),
            completed_at: Some("2026-12-02T00:00:00Z".to_string()),
            archived_at: None,
            rank: 0,
            parent_id: None,
            due_on: None,
            estimate_minutes: None,
            spent_minutes: None,
            awaiting_agent_work: false,
            goal_item: false,
        }
    }

    #[test]
    fn renders_the_retro_template() {
        let snapshots = vec![SprintSnapshot {
            sprint_id: 1,
            day: "2026-12-14".to_string(),
            remaining_points: 3,
            done_points: 5,
        }];
        let markdown = render_retro(&sprint(), &[item()], &snapshots);
        assert!(markdown.contains("# Retrospective · sprint-1"));
        assert!(markdown.contains("- Capacity: 20 points"));
        assert!(markdown.contains("- Committed: 8 points"));
        assert!(markdown.contains("- Velocity: 5 points (1)"));
        assert!(markdown.contains("- Remaining at close: 3 points"));
        assert!(markdown.contains("S-1 finished work (5 pts)"));
        assert!(markdown.contains("## What went well"));
        assert!(markdown.contains("## Action items"));
    }

    #[test]
    fn sanitizes_windows_and_slashes_in_file_names() {
        assert_eq!(file_stem("sprint/2026 12"), "sprint-2026-12");
    }
}
