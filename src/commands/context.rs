use std::path::PathBuf;

use anyhow::{Context, anyhow};

use crate::config::Config;
use crate::domain::Board;
use crate::herdr::PluginContext;
use crate::service::{
    RepoBoard, chosen_board, create_repo_board, find_repo_board, follow_repo, repo_root,
    unsaved_repo_board,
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

/// The board for a command that only reads, and the store to read it from. It looks
/// the same where there is none yet, and leaves neither a board nor a database behind.
pub fn look_up_board(ctx: Ctx<'_>) -> anyhow::Result<(Store, Board)> {
    let mut store = Store::open_default_for_reading().context("open scrum database")?;
    let found = resolve(&mut store, ctx, IfNone::Pretend).inspect(print_move)?;
    Ok((store, found.board))
}

/// Like [`resolve_board`], but leaves it to the caller to tell the user of a move.
pub fn resolve_board_silently(store: &mut Store, ctx: Ctx<'_>) -> anyhow::Result<RepoBoard> {
    resolve(store, ctx, IfNone::Create)
}

/// [`look_up_board`] if `only_reads`, as a dry run does, and else [`resolve_board`].
pub fn open_board(ctx: Ctx<'_>, only_reads: bool) -> anyhow::Result<(Store, Board)> {
    if only_reads {
        return look_up_board(ctx);
    }
    let mut store = Store::open_default().context("open scrum database")?;
    let found = resolve_board(&mut store, ctx)?;
    Ok((store, found.board))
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
    if let Some(value) = ctx.board {
        let board = store
            .board_by_slug_or_id(value)?
            .ok_or_else(|| anyhow!("board not found: {value}"))?;
        return Ok(chosen_board(store, board, &current_cwd())?);
    }
    if let Some(value) = ctx.config.default_board.as_deref()
        && let Some(board) = store.board_by_slug_or_id(value)?
    {
        return Ok(chosen_board(store, board, &current_cwd())?);
    }

    let root = repo_root(&current_cwd());
    let found = match find_repo_board(store, &root)? {
        Some(found) => found,
        None if if_none == IfNone::Pretend => unsaved_repo_board(store, &root)?.into(),
        None => create_repo_board(store, &root)?.into(),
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
