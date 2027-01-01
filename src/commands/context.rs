//! Which board a command is about, whether that is its own or a Board Copy, and whether the command
//! may change it.

use std::borrow::Cow;
use std::path::PathBuf;
use std::slice;

use anyhow::{Context, anyhow, bail};
use jiff::Timestamp;

use super::watch::ago;
use crate::config::Config;
use crate::domain::{Board, JoinedBoard};
use crate::herdr::{Herdr, PluginContext};
pub use crate::service::as_of;
use crate::service::joined_boards::CopyDoubt;
use crate::service::{
    Refusal, RepoBoard, chosen_board, create_repo_board, find_repo_board, follow_repo,
    joined_boards, received, recognize, repo_root, unsaved_repo_board,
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

/// The board to work on. A repository gets one the first time. Refused if the repository
/// shows the board of another Machine, which can only be changed there.
pub fn resolve_board(store: &mut Store, ctx: Ctx<'_>) -> anyhow::Result<RepoBoard> {
    let found = resolve(store, ctx, IfNone::Create).inspect(print_move)?;
    guard_own(store, &found.board)?;
    Ok(found)
}

/// Like [`resolve_board`], for what an agent does with the item `key`, and with the settings
/// that count for that. An item that was dispatched to this computer is on its own board, also
/// while the board of the Main Machine is shown in the place of that. Only whoever works on it
/// can change it there: nobody else sees that board.
pub fn resolve_board_of<'a>(
    store: &mut Store,
    ctx: Ctx<'a>,
    key: &str,
) -> anyhow::Result<(Board, Cow<'a, Config>)> {
    let board = resolve_own_board(store, ctx)?;
    if let Some(config) = config_for_worker(store, ctx, &board, key)? {
        return Ok((board, Cow::Owned(config)));
    }
    if let Some(joined) = store.joined_board(board.id)? {
        let is_here = received::config_of(store, ctx.config, &board, key)?.is_some();
        return Err(match is_here {
            true => Refusal::WorkedOnHere {
                key: key.to_string(),
                board: joined.slug,
                machine: joined.main_machine,
            },
            false => joined.into(),
        }
        .into());
    }
    Ok((board, Cow::Borrowed(ctx.config)))
}

/// The settings that count for the item `key` of the own board `board`, if that was dispatched to
/// this computer and whoever runs the command works on it. What reads the item and what changes
/// it both go by this.
fn config_for_worker(
    store: &Store,
    ctx: Ctx<'_>,
    board: &Board,
    key: &str,
) -> anyhow::Result<Option<Config>> {
    match store.get_item(board.id, key)? {
        Some(item) if received::is_worked_on_by_caller(store, board, &item)? => {
            received::config_of(store, ctx.config, board, key)
        }
        _ => Ok(None),
    }
}

/// Where [`look_up_board_of`] has found an item.
pub struct Place<'a> {
    pub store: Store,
    pub board: Board,
    /// The settings that count for the item, as far as this computer knows them.
    pub config: Cow<'a, Config>,
    /// Whether this is the copy of a board of another Machine, which has settings of its own.
    pub is_copy: bool,
}

/// Where `item focus` looks: the board itself, or the Board Copy of another Machine's board,
/// with what this computer has of the Joined Board.
pub struct FocusPlace {
    pub store: Store,
    pub board: Board,
    /// When `store` is a Board Copy: the database of this computer and the Joined Board.
    pub local: Option<(Store, JoinedBoard)>,
}

/// Like [`look_up_board`], for `item focus`, which also needs what this computer received when
/// it shows a Board Copy.
pub fn look_up_focus_board(ctx: Ctx<'_>) -> anyhow::Result<FocusPlace> {
    let (mut store, own) = look_up_place(ctx)?;
    let Some(joined) = store.joined_board(own.id)? else {
        return Ok(FocusPlace {
            store,
            board: own,
            local: None,
        });
    };
    let (copy, board) = read_copy(&mut store, &joined)?;
    Ok(FocusPlace {
        store: copy,
        board,
        local: Some((store, joined)),
    })
}

/// Like [`look_up_board`], for a command about the item `key`. If that was dispatched to this
/// computer, whoever works on it gets what they change with [`resolve_board_of`]. For everybody
/// else, the copy says more: where the item is on the board, and what came before.
pub fn look_up_board_of<'a>(ctx: Ctx<'a>, key: &str) -> anyhow::Result<Place<'a>> {
    let (store, board) = look_up_place(ctx)?;
    if let Some(config) = config_for_worker(&store, ctx, &board, key)? {
        return Ok(Place {
            store,
            board,
            config: Cow::Owned(config),
            is_copy: false,
        });
    }
    let is_copy = store.joined_board(board.id)?.is_some();
    let (store, board) = shown_at(store, board)?;
    Ok(Place {
        store,
        board,
        config: Cow::Borrowed(ctx.config),
        is_copy,
    })
}

/// The board for a command that only reads, and the store to read it from. It looks
/// the same where there is none yet, and leaves neither a board nor a database behind.
///
/// For the board of another Machine, that is a copy of it, for which this asks the Hub. It says on
/// the standard error whether the copy is the newest.
pub fn look_up_board(ctx: Ctx<'_>) -> anyhow::Result<(Store, Board)> {
    let (store, board) = look_up_place(ctx)?;
    shown_at(store, board)
}

/// What this computer shows in the place of its own `board`.
fn shown_at(mut store: Store, board: Board) -> anyhow::Result<(Store, Board)> {
    match store.joined_board(board.id)? {
        Some(joined) => read_copy(&mut store, &joined),
        None => Ok((store, board)),
    }
}

/// Like [`look_up_board`], for a command that writes nothing itself, but previews or does
/// something that only makes sense where the board can be changed.
pub fn look_up_own_board(ctx: Ctx<'_>) -> anyhow::Result<(Store, Board)> {
    let (store, board) = look_up_place(ctx)?;
    guard_own(&store, &board)?;
    Ok((store, board))
}

/// The board of this computer, also if that of another Machine is shown in its place.
pub fn look_up_place(ctx: Ctx<'_>) -> anyhow::Result<(Store, Board)> {
    let mut store = Store::open_default_for_reading().context("open scrum database")?;
    let found = resolve(&mut store, ctx, IfNone::Pretend).inspect(print_move)?;
    Ok((store, found.board))
}

/// Refuse to change a board that this computer only has a copy of.
pub fn guard_own(store: &Store, board: &Board) -> anyhow::Result<()> {
    if let Some(joined) = store.joined_board(board.id)? {
        return Err(Refusal::from(joined).into());
    }
    Ok(())
}

fn read_copy(store: &mut Store, joined: &JoinedBoard) -> anyhow::Result<(Store, Board)> {
    let JoinedBoard {
        slug, main_machine, ..
    } = joined;
    let doubt = joined_boards::get_newest(store, slice::from_ref(joined)).pop();
    let doubt = doubt.flatten();
    let copy = joined_boards::open_copy(store, joined)
        .with_context(|| format!("cannot open the copy of board {slug} from {main_machine}"))?;
    let Some(copy) = copy else {
        let why = doubt.unwrap_or(CopyDoubt::NotInTime);
        bail!("there is no copy of board {slug} from {main_machine} here yet: {why}");
    };
    let at = as_of(copy.made_at);
    let age = ago(Timestamp::now().duration_since(copy.made_at));
    match doubt {
        None => eprintln!(
            "note: this is board {slug} of {main_machine}, up to date: nothing has changed there \
             since {at} ({age} ago); it can only be changed there"
        ),
        Some(doubt) => {
            eprintln!(
                "note: this is board {slug} of {main_machine} only as of {at} ({age} ago); it can \
                 only be changed there"
            );
            eprintln!("warning: there may be newer changes: {doubt}");
        }
    }
    Ok((copy.store, copy.board))
}

/// The board of this computer, also if that of another Machine is shown in its place.
pub fn resolve_own_board(store: &mut Store, ctx: Ctx<'_>) -> anyhow::Result<Board> {
    let found = resolve(store, ctx, IfNone::Create).inspect(print_move)?;
    Ok(found.board)
}

/// Like [`resolve_own_board`], but leaves it to the caller to tell the user of a move.
pub fn resolve_board_silently(store: &mut Store, ctx: Ctx<'_>) -> anyhow::Result<RepoBoard> {
    resolve(store, ctx, IfNone::Create)
}

/// [`look_up_own_board`] if `only_previews`, as a dry run does, and else [`resolve_board`].
pub fn open_board(ctx: Ctx<'_>, only_previews: bool) -> anyhow::Result<(Store, Board)> {
    if only_previews {
        return look_up_own_board(ctx);
    }
    let mut store = Store::open_default().context("open scrum database")?;
    let found = resolve_board(&mut store, ctx)?;
    Ok((store, found.board))
}

/// Like [`resolve_board_silently`], but if the repository has moved, it is left to the next
/// command to record that and to tell the user, who does not see what this one prints.
pub fn resolve_board_unseen(store: &mut Store, ctx: Ctx<'_>) -> anyhow::Result<Board> {
    Ok(find_board(store, ctx, IfNone::Create)?.board)
}

/// The same, but where there is none yet, it leaves neither a board nor a database behind.
pub fn find_board_unseen(ctx: Ctx<'_>) -> anyhow::Result<(Store, Board)> {
    let mut store = Store::open_default_for_reading()?;
    let found = find_board(&mut store, ctx, IfNone::Pretend)?;
    Ok((store, found.board))
}

fn resolve(store: &mut Store, ctx: Ctx<'_>, if_none: IfNone) -> anyhow::Result<RepoBoard> {
    loop {
        let found = find_board(store, ctx, if_none)?;
        // Another command may have recorded the move first. Then look again: that
        // could have been in another repository.
        if follow_repo(store, &found)? {
            // Whatever needs Herdr after this says so itself if it does not answer.
            let _ = recognize(store, &Herdr::new());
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
        let board = board_named(store, value)?;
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

/// The board called `value`, its slug or id. A joined board can also be called as it is on
/// its Main Machine.
pub fn board_named(store: &Store, value: &str) -> anyhow::Result<Board> {
    if let Some(board) = store.board_by_slug_or_id(value)? {
        return Ok(board);
    }
    let joined = store.joined_boards()?;
    let joined = joined.iter().find(|joined| joined.slug == value);
    let board = joined.map(|joined| store.board_by_id(joined.board_id));
    let board = board.transpose()?.flatten();
    board.ok_or_else(|| anyhow!("board not found: {value}"))
}

/// Where the user is: the focused pane's directory in a plugin action, else
/// the process's own.
pub fn current_cwd() -> PathBuf {
    PluginContext::from_env()
        .and_then(|context| context.focused_pane_cwd.or(context.workspace_cwd))
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
}
