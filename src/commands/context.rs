use std::path::PathBuf;

use anyhow::anyhow;

use crate::config::Config;
use crate::domain::Board;
use crate::herdr::PluginContext;
use crate::service::{
    RepoBoard, create_repo_board, find_repo_board, follow_repo, repo_root, unsaved_repo_board,
};
use crate::store::Store;

/// What every command gets from `main`: the `--board` flag and the plugin
/// config, loaded once for the whole operation.
#[derive(Clone, Copy)]
pub struct Ctx<'a> {
    pub board: Option<&'a str>,
    pub config: &'a Config,
}

/// What to do in a repository, or another directory, that has no board.
#[derive(Clone, Copy, PartialEq, Eq)]
enum IfNone {
    Create,
    /// Go on with an empty board that is not in the database.
    Pretend,
}

/// The board to work on. A repository gets one the first time.
pub fn resolve_board(store: &mut Store, ctx: Ctx<'_>) -> anyhow::Result<RepoBoard> {
    resolve(store, ctx, IfNone::Create).inspect(print_move)
}

/// The board for a command that only reads. It looks the same where there is none
/// yet, and leaves no board behind there.
pub fn look_up_board(store: &mut Store, ctx: Ctx<'_>) -> anyhow::Result<RepoBoard> {
    resolve(store, ctx, IfNone::Pretend).inspect(print_move)
}

/// Like [`resolve_board`], but leaves it to the caller to tell the user of a move.
pub fn resolve_board_silently(store: &mut Store, ctx: Ctx<'_>) -> anyhow::Result<RepoBoard> {
    resolve(store, ctx, IfNone::Create)
}

/// For a command that can be a dry run, which leaves no board behind either.
pub fn resolve_board_or_dry_run(
    store: &mut Store,
    ctx: Ctx<'_>,
    dry_run: bool,
) -> anyhow::Result<RepoBoard> {
    if dry_run {
        look_up_board(store, ctx)
    } else {
        resolve_board(store, ctx)
    }
}

/// Like [`resolve_board`], but if the repository has moved, it is left to the next
/// command to record that and to tell the user, who does not see what this one prints.
pub fn resolve_board_unseen(store: &mut Store, ctx: Ctx<'_>) -> anyhow::Result<Board> {
    Ok(find_board(store, ctx, IfNone::Create)?.board)
}

fn resolve(store: &mut Store, ctx: Ctx<'_>, if_none: IfNone) -> anyhow::Result<RepoBoard> {
    loop {
        let found = find_board(store, ctx, if_none)?;
        // Another command may have recorded the move first. Then look again: that
        // could have been in another repository.
        if follow_repo(store, &found)? {
            return Ok(found);
        }
    }
}

fn print_move(found: &RepoBoard) {
    let board = &found.board;
    if let (Some(from), Some(to)) = (&found.moved_from, &board.repo_root) {
        eprintln!(
            "note: board {} follows its repository, which moved from {from} to {to}",
            board.slug
        );
    }
}

fn find_board(store: &mut Store, ctx: Ctx<'_>, if_none: IfNone) -> anyhow::Result<RepoBoard> {
    let chosen = |board| RepoBoard {
        board,
        moved_from: None,
    };
    if let Some(value) = ctx.board {
        return store
            .board_by_slug_or_id(value)?
            .map(chosen)
            .ok_or_else(|| anyhow!("board not found: {value}"));
    }
    if let Some(value) = ctx.config.default_board.as_deref()
        && let Some(board) = store.board_by_slug_or_id(value)?
    {
        return Ok(chosen(board));
    }

    let root = repo_root(&current_cwd());
    let found = match find_repo_board(store, &root)? {
        Some(found) => found,
        None if if_none == IfNone::Pretend => chosen(unsaved_repo_board(store, &root)?),
        None => chosen(create_repo_board(store, &root)?),
    };
    let slug = &found.board.slug;
    if found.board.archived_at.is_some() {
        return Err(anyhow!(
            "board {slug} is archived; run `herdr-scrum boards unarchive {slug}` \
             or pass --board {slug}"
        ));
    }
    Ok(found)
}

/// Where the user is: the focused pane's directory in a plugin action, else
/// the process's own.
pub fn current_cwd() -> PathBuf {
    PluginContext::from_env()
        .and_then(|context| context.focused_pane_cwd.or(context.workspace_cwd))
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
}
