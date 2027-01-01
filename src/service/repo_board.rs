//! Which board belongs to a directory: every repository has its own.
//!
//! The path tells repositories apart. The folder name counts only where the path
//! cannot help: for a board without one, and for a repository that has moved.

use std::cmp::Reverse;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::worktree::main_checkout;
use crate::domain::Board;
use crate::process;
use crate::store::{Store, StoreError};

/// The board of a repository.
#[derive(Debug)]
pub struct RepoBoard {
    /// With the path at which the repository is now.
    pub board: Board,
    /// The path that the database still has, if the repository has moved since.
    /// [`follow_repo`] updates it.
    pub moved_from: Option<String>,
}

impl From<Board> for RepoBoard {
    fn from(board: Board) -> Self {
        Self {
            board,
            moved_from: None,
        }
    }
}

/// The top directory of the checkout that `cwd` is in, or `cwd` itself outside a
/// repository.
pub fn repo_root(cwd: &Path) -> PathBuf {
    git_root(cwd).unwrap_or_else(|| cwd.to_path_buf())
}

/// The board of the repository at `root`, if it has one, which may be archived.
pub fn find_repo_board(store: &Store, root: &Path) -> Result<Option<RepoBoard>, StoreError> {
    let boards = store.list_boards()?;
    // A repository has one board, also in the worktrees of its items. One that was
    // made for a worktree earlier stays in use there until it is archived.
    let own = recorded_at(&boards, root).or_else(|| without_path(&boards, root));
    if let Some(board) = own
        && board.archived_at.is_none()
    {
        return Ok(Some(board.clone().into()));
    }

    let repo = main_checkout(root).unwrap_or_else(|| root.to_path_buf());
    let known = recorded_at(&boards, &repo)
        .or_else(|| without_path(&boards, &repo))
        .or_else(|| of_a_worktree(&boards, &repo));
    if let Some(board) = known {
        return Ok(Some(board.clone().into()));
    }
    if let Some(board) = moved_to(&boards, &repo) {
        return Ok(Some(board));
    }
    if let Some(board) = own {
        return Ok(Some(board.clone().into()));
    }
    Ok(moved_to(&boards, root))
}

/// `board`, which the user has chosen wherever they are. If its repository is gone, and
/// the one that they are in would get this very board without the choice, it is that one.
pub fn chosen_board(store: &Store, board: Board, cwd: &Path) -> Result<RepoBoard, StoreError> {
    if missing_repo(&board).is_some()
        && let Some(here) = find_repo_board(store, &repo_root(cwd))?
        && here.board.id == board.id
    {
        return Ok(here);
    }
    Ok(board.into())
}

/// Make the first board of the repository at `root`.
pub fn create_repo_board(store: &mut Store, root: &Path) -> Result<Board, StoreError> {
    let name = folder_name(root);
    store.get_or_create_board(&slugify(&name), &name, Some(root))
}

/// The board that [`create_repo_board`] would make, for a command that only reads.
/// It is not in the database, so whatever is looked up for it is empty.
pub fn unsaved_repo_board(store: &Store, root: &Path) -> Result<Board, StoreError> {
    let name = folder_name(root);
    store.unsaved_board(&slugify(&name), &name, root)
}

/// Record where the repository of `found` is now. `false` if the database no longer
/// has the path that it moved from, because another command was faster.
pub fn follow_repo(store: &mut Store, found: &RepoBoard) -> Result<bool, StoreError> {
    match (&found.moved_from, &found.board.repo_root) {
        (Some(from), Some(to)) => store.move_board_repo(found.board.id, from, to),
        _ => Ok(true),
    }
}

/// The recorded path of the board's repository, if there is no directory any more.
pub fn missing_repo(board: &Board) -> Option<&Path> {
    recorded_path(board).filter(|path| is_gone(path))
}

fn is_gone(path: &Path) -> bool {
    match std::fs::metadata(path) {
        Ok(found) => !found.is_dir(),
        // Any other error, such as a lack of permission, does not say so.
        Err(error) => matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory),
    }
}

/// A relative path, which `restore --repo-root` accepts, would lead somewhere else
/// from every directory.
fn recorded_path(board: &Board) -> Option<&Path> {
    let path = board.repo_root.as_deref().map(Path::new);
    path.filter(|path| path.is_absolute())
}

fn recorded_at<'a>(boards: &'a [Board], root: &Path) -> Option<&'a Board> {
    let root = canonical(root);
    let slug = slugify(&folder_name(&root));
    boards
        .iter()
        .filter(|board| recorded_path(board).is_some_and(|path| canonical(path) == root))
        // A restored copy has the path of the original.
        .min_by_key(|board| (board.archived_at.is_some(), board.slug != slug, board.id))
}

fn without_path<'a>(boards: &'a [Board], root: &Path) -> Option<&'a Board> {
    let slug = slugify(&folder_name(root));
    boards
        .iter()
        .find(|board| recorded_path(board).is_none() && board.slug == slug)
}

/// The board that was made in a worktree of `repo` with the same folder name, or with
/// the same slug by an earlier version. Tools that keep worktrees in directories of
/// their own name them like that.
fn of_a_worktree<'a>(boards: &'a [Board], repo: &Path) -> Option<&'a Board> {
    let root = canonical(repo);
    let slug = slugify(&folder_name(repo));
    boards.iter().find(|board| {
        recorded_path(board).is_some_and(|path| {
            (same_name(path, repo) || board.slug == slug)
                && main_checkout(path).is_some_and(|main| canonical(&main) == root)
        })
    })
}

/// The board of a repository with the same folder name as `root`, which is no longer
/// where it was. An archived board stays with the repository that is gone.
fn moved_to(boards: &[Board], root: &Path) -> Option<RepoBoard> {
    let slug = slugify(&folder_name(root));
    let left_behind = boards.iter().filter_map(|board| {
        let path = missing_repo(board)?;
        (board.archived_at.is_none() && same_name(path, root)).then_some((board, path))
    });
    // When a folder with several repositories has moved, the folders above tell which
    // `api` was which.
    let (board, path) = left_behind.max_by_key(|(board, path)| {
        let is_first = board.slug == slug;
        (shared_tail(path, root), is_first, Reverse(board.id))
    })?;
    Some(RepoBoard {
        moved_from: Some(path.to_string_lossy().into_owned()),
        board: Board {
            repo_root: Some(root.to_string_lossy().into_owned()),
            ..board.clone()
        },
    })
}

/// How many folders at the end of both paths have the same names.
fn shared_tail(one: &Path, other: &Path) -> usize {
    let pairs = one.components().rev().zip(other.components().rev());
    pairs.take_while(|(one, other)| one == other).count()
}

/// Not by the slug: `foo.bar` and `foo-bar` have the same one, and so have all names
/// without ASCII letters and digits.
fn same_name(one: &Path, other: &Path) -> bool {
    one.file_name().is_some() && one.file_name() == other.file_name()
}

/// One path for each directory: without symbolic links and, where the file system
/// ignores case, in the case that it has on disk.
fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// The top directory of the checkout that `cwd` is in.
pub(super) fn git_root(cwd: &Path) -> Option<PathBuf> {
    let output = process::output(
        Command::new("git")
            .arg("-C")
            .arg(cwd)
            .args(["rev-parse", "--show-toplevel"]),
    )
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
    use super::*;

    #[test]
    fn slugifies_repo_names() {
        assert_eq!(slugify("herdr-scrum"), "herdr-scrum");
        assert_eq!(slugify("MeePwn's Wiki"), "meepwn-s-wiki");
        assert_eq!(slugify("  "), "default");
        assert_eq!(slugify("记账本"), "default");
        for name in [
            "herdr-scrum",
            "MeePwn's Wiki",
            "  ",
            "记账本",
            "A B_C.D",
            "123",
        ] {
            assert!(
                crate::domain::is_valid_board_slug(&slugify(name)),
                "{name}: {}",
                slugify(name)
            );
        }
    }

    #[test]
    fn only_one_of_two_commands_records_a_move() {
        let dir = tempfile::tempdir().expect("tempdir");
        let new = dir.path().join("api");
        std::fs::create_dir(&new).expect("mkdir");
        let mut store = Store::open_in_memory().expect("store");
        create_repo_board(&mut store, Path::new("/gone/api")).expect("board");

        let find = |store: &Store| {
            let found = find_repo_board(store, &new).expect("look up");
            found.expect("a board")
        };
        let (one, other) = (find(&store), find(&store));
        assert_eq!(one.moved_from.as_deref(), Some("/gone/api"));
        assert!(follow_repo(&mut store, &one).expect("follow"));
        assert!(!follow_repo(&mut store, &other).expect("follow"));
        assert_eq!(find(&store).moved_from, None);
    }

    /// Two commands can find no board at the same time.
    #[test]
    fn a_repository_gets_one_board() {
        let mut store = Store::open_in_memory().expect("store");
        let mut create = |root| create_repo_board(&mut store, Path::new(root)).expect("board");
        let first = create("/a/api");
        assert_eq!(create("/a/api").id, first.id);
        assert_eq!(create("/b/api").slug, "api-2");
        assert_eq!(create("/c/api-2").slug, "api-2-2");
        assert_eq!(create("/d/api").slug, "api-3");
    }
}
