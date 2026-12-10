use std::path::Path;

use anyhow::{Context, anyhow};
use serde::Serialize;

use crate::domain::{Board, Item, Status};
use crate::herdr::Herdr;
use crate::store::Store;

use super::badges::{clear_item_badges, refresh_item_badges};

#[derive(Debug, Clone)]
pub struct StartOptions {
    pub agent_kind: String,
    /// Native arguments passed to the agent binary after `--`.
    pub agent_args: Vec<String>,
    pub dry_run: bool,
}

impl Default for StartOptions {
    fn default() -> Self {
        Self {
            agent_kind: "claude".to_string(),
            agent_args: Vec::new(),
            dry_run: false,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct StartOutcome {
    pub key: String,
    pub workspace_id: Option<String>,
    pub pane_id: Option<String>,
    pub agent_name: String,
    pub workspace_label: String,
    pub prompt: String,
    pub agent_args: Vec<String>,
    pub dry_run: bool,
    pub prompt_error: Option<String>,
}

pub fn start_item(
    store: &mut Store,
    board: &Board,
    item: &Item,
    options: &StartOptions,
) -> anyhow::Result<StartOutcome> {
    if item.status != Status::Ready {
        return Err(anyhow!(
            "{} is {}; move it to Ready before starting",
            item.key,
            item.status.label()
        ));
    }

    let repo_root = board.repo_root.as_deref().ok_or_else(|| {
        anyhow!(
            "board {} has no repo_root; open it from a repository",
            board.slug
        )
    })?;
    let repo = Path::new(repo_root);
    if !repo.is_dir() {
        return Err(anyhow!("repository path does not exist: {repo_root}"));
    }

    let prompt = build_prompt(item, repo_root);
    let label = workspace_label(item);
    let herdr = Herdr::new();

    if options.dry_run {
        return Ok(StartOutcome {
            key: item.key.clone(),
            workspace_id: None,
            pane_id: None,
            agent_name: base_agent_name(item),
            workspace_label: label,
            prompt,
            agent_args: options.agent_args.clone(),
            dry_run: true,
            prompt_error: None,
        });
    }

    // A link only blocks a start while its agent is still alive. A workspace
    // that was closed (or an agent that exited) leaves a stale link behind;
    // clear it so the item can be restarted instead of dead-ending here.
    let mut item = item.clone();
    if item.agent_name.is_some() || item.pane_id.is_some() {
        if linked_agent_alive(&herdr, &item) {
            return Err(anyhow!(
                "{} is already linked to agent {} / pane {}; unlink it first (`item unlink {}`)",
                item.key,
                item.agent_name.as_deref().unwrap_or("-"),
                item.pane_id.as_deref().unwrap_or("-"),
                item.key
            ));
        }
        clear_item_badges(&herdr, &item);
        item = store.unlink_item(board.id, &item.key)?;
    }

    let agent_name = agent_name_for(&item, &herdr)?;
    let created = herdr
        .workspace_create(repo, &label)
        .with_context(|| format!("create workspace for {}", item.key))?;

    let workspace_id = created.workspace.workspace_id;
    let pane_id = created.root_pane.pane_id;
    if workspace_id.is_empty() || pane_id.is_empty() {
        return Err(anyhow!("herdr returned an incomplete workspace/pane id"));
    }

    if let Err(error) = herdr.agent_start(
        &agent_name,
        &options.agent_kind,
        &pane_id,
        &options.agent_args,
    ) {
        let _ = herdr.workspace_close(&workspace_id);
        return Err(error).with_context(|| {
            format!(
                "start {} agent {} in workspace {}",
                options.agent_kind, agent_name, workspace_id
            )
        });
    }

    let prompt_error = herdr
        .agent_prompt(&agent_name, &prompt)
        .err()
        .map(|error| error.to_string());

    let linked =
        match store.start_item_link(board.id, &item.key, &workspace_id, &pane_id, &agent_name) {
            Ok(item) => item,
            Err(error) => {
                let _ = herdr.workspace_close(&workspace_id);
                return Err(error.into());
            }
        };
    refresh_item_badges(&herdr, &linked);

    Ok(StartOutcome {
        key: item.key.clone(),
        workspace_id: Some(workspace_id),
        pane_id: Some(pane_id),
        agent_name,
        workspace_label: label,
        prompt,
        agent_args: options.agent_args.clone(),
        dry_run: false,
        prompt_error,
    })
}

fn base_agent_name(item: &Item) -> String {
    format!("scrum-{}", item.key.to_ascii_lowercase())
}

fn linked_agent_alive(herdr: &Herdr, item: &Item) -> bool {
    let Ok(list) = herdr.agents() else {
        return true;
    };
    list.agents.iter().any(|agent| {
        (item.pane_id.is_some() && agent.pane_id == item.pane_id)
            || (item.agent_name.is_some() && agent.name == item.agent_name)
    })
}

fn agent_name_for(item: &Item, herdr: &Herdr) -> anyhow::Result<String> {
    let base = base_agent_name(item);
    let existing = herdr
        .agents()
        .map(|list| {
            list.agents
                .into_iter()
                .filter_map(|agent| agent.name)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    if !existing.iter().any(|name| name == &base) {
        return Ok(base);
    }

    for suffix in 2..=20 {
        let candidate = format!("{base}-{suffix}");
        if !existing.iter().any(|name| name == &candidate) {
            return Ok(candidate);
        }
    }

    Err(anyhow!(
        "cannot find a free agent name for {} (tried {base}, {base}-2..{base}-20)",
        item.key
    ))
}

fn workspace_label(item: &Item) -> String {
    let mut label = format!("[{}] {}", item.key, item.title);
    if label.chars().count() > 80 {
        label = label.chars().take(77).collect::<String>() + "...";
    }
    label
}

fn build_prompt(item: &Item, repo_root: &str) -> String {
    let description = item.description.as_deref().unwrap_or("(none)");
    let acceptance = item.acceptance.as_deref().unwrap_or("(none)");
    let points = item
        .points
        .map(|points| points.to_string())
        .unwrap_or_else(|| "(none)".to_string());

    format!(
        "You are working on Scrum item {key}: {title}\n\n\
         Type: {kind}\n\
         Priority: P{priority}\n\
         Points: {points}\n\
         Repository: {repo_root}\n\n\
         Description:\n{description}\n\n\
         Acceptance criteria:\n{acceptance}\n\n\
         Instructions:\n\
         - Implement the item in this repository.\n\
         - Run the relevant tests.\n\
         - Do not mark the item done yourself. When finished, leave a short summary; a human will review and accept it.\n\
         - If you are blocked, ask a clear question and wait.\n",
        key = item.key,
        title = item.title,
        kind = item.kind.as_str(),
        priority = item.priority,
        points = points,
        repo_root = repo_root,
        description = description,
        acceptance = acceptance,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Item, ItemKind};

    fn item() -> Item {
        Item {
            id: 1,
            board_id: 1,
            key: "S-12".to_string(),
            kind: ItemKind::Task,
            title: "Fix login timeout".to_string(),
            description: Some("Session expires too early.".to_string()),
            acceptance: Some("Users stay signed in for 24h.".to_string()),
            status: Status::Ready,
            priority: 2,
            points: Some(3),
            sprint_id: None,
            workspace_id: None,
            pane_id: None,
            agent_name: None,
            blocked_by: None,
            labels: vec![],
            external_ref: None,
            created_at: "2026-12-10T00:00:00Z".to_string(),
            updated_at: "2026-12-10T00:00:00Z".to_string(),
            completed_at: None,
        }
    }

    #[test]
    fn prompt_contains_item_and_human_gate() {
        let prompt = build_prompt(&item(), "/tmp/repo");
        assert!(prompt.contains("S-12"));
        assert!(prompt.contains("Fix login timeout"));
        assert!(prompt.contains("Users stay signed in for 24h."));
        assert!(prompt.contains("Do not mark the item done yourself"));
    }

    #[test]
    fn agent_name_is_derived_from_key() {
        assert_eq!(base_agent_name(&item()), "scrum-s-12");
    }
}
