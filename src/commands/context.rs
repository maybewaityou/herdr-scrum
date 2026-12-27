use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::anyhow;

use crate::config::Config;
use crate::domain::Board;
use crate::herdr::PluginContext;
use crate::service::worktree::main_checkout;
use crate::store::Store;

pub struct ResolvedBoard {
    pub board: Board,
    #[allow(dead_code)] // M2 uses this to create workspaces.
    pub cwd: PathBuf,
}

/// What every command gets from `main`: the `--board` flag and the plugin
/// config, loaded once for the whole operation.
#[derive(Clone, Copy)]
pub struct Ctx<'a> {
    pub board: Option<&'a str>,
    pub config: &'a Config,
}

pub fn resolve_board(store: &mut Store, ctx: Ctx<'_>) -> anyhow::Result<ResolvedBoard> {
    if let Some(value) = ctx.board {
        let board = store
            .board_by_slug_or_id(value)?
            .ok_or_else(|| anyhow!("board not found: {value}"))?;
        return Ok(ResolvedBoard {
            cwd: board_cwd(&board),
            board,
        });
    }

    if let Some(value) = ctx.config.default_board.as_deref()
        && let Some(board) = store.board_by_slug_or_id(value)?
    {
        return Ok(ResolvedBoard {
            cwd: board_cwd(&board),
            board,
        });
    }

    let cwd = current_cwd();
    let mut root = git_root(&cwd).unwrap_or(cwd);
    // A repository has one board, also in the worktrees of its items. One that
    // was made for a worktree earlier stays in use there until it is archived.
    if store
        .board_by_slug(&slugify(&folder_name(&root)))?
        .is_none_or(|board| board.archived_at.is_some())
        && let Some(main) = main_checkout(&root)
        && store
            .board_by_slug(&slugify(&folder_name(&main)))?
            .is_some()
    {
        root = main;
    }
    let name = folder_name(&root);
    let slug = slugify(&name);
    let board = store.get_or_create_board(&slug, &name, Some(&root))?;
    if board.archived_at.is_some() {
        return Err(anyhow!(
            "board {} is archived; run `herdr-scrum boards unarchive {}` or pass --board {}",
            board.slug,
            board.slug,
            board.slug
        ));
    }

    Ok(ResolvedBoard { board, cwd: root })
}

fn board_cwd(board: &Board) -> PathBuf {
    board
        .repo_root
        .as_ref()
        .map(PathBuf::from)
        .unwrap_or_else(current_cwd)
}

/// Where the user is: the focused pane's directory in a plugin action, else
/// the process's own.
pub fn current_cwd() -> PathBuf {
    PluginContext::from_env()
        .and_then(|context| context.focused_pane_cwd.or(context.workspace_cwd))
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
}

fn git_root(cwd: &Path) -> Option<PathBuf> {
    let output = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .ok()?;

    if !output.status.success() {
        return None;
    }

    let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!value.is_empty()).then(|| PathBuf::from(value))
}

fn folder_name(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("scrum")
        .to_string()
}

fn slugify(name: &str) -> String {
    let mut slug = String::new();
    let mut last_dash = false;

    for character in name.chars() {
        if character.is_ascii_alphanumeric() {
            slug.push(character.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !slug.is_empty() {
            slug.push('-');
            last_dash = true;
        }
    }

    let slug = slug.trim_matches('-').to_string();
    if slug.is_empty() {
        "default".to_string()
    } else {
        slug
    }
}

#[cfg(test)]
mod tests {
    use super::slugify;

    #[test]
    fn slugifies_repo_names() {
        assert_eq!(slugify("herdr-scrum"), "herdr-scrum");
        assert_eq!(slugify("MeePwn's Wiki"), "meepwn-s-wiki");
        assert_eq!(slugify("  "), "default");
    }
}
