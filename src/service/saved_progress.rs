//! The Saved Progress of the items that this computer, the Main Machine, has given to others.
//!
//! What a Machine tells while its agent is at work is only recorded when it arrives, see
//! [`super::messages`]. A process of its own ([`keep`]) then takes the commits out of the file
//! and has `refs/scrum/saved/` refer to them, always only to the newest. The branch of the item
//! stays as it is: it belongs to the Completion Report.
//!
//! That changes when the item is taken back. Whoever goes on with it goes on with its branch, so
//! that gets what was saved, provided that nothing on it is lost ([`bring_back`]). If the Machine
//! is online, it then sends its last state, and the same happens once more when that is here,
//! unless somebody has already gone on with the item.
//!
//! A commit with what was not committed over there never gets on the branch. It stays at the ref,
//! on top of the commit that the branch is at, and the next agent gets it as Earlier Work, see
//! [`super::earlier_work`].

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::anyhow;
use jiff::Timestamp;

use super::auto_review::tab::Alive;
use super::bundle::{
    Bundle, BundleError, Destination, Keep, forget, git, line_of, point, take_out,
};
use super::finalize::{branch_is_merged, rev_parse};
use super::incoming::move_branch;
use super::live_connection;
use super::messages::files::Files;
use super::start::worktree_branch;
use super::start_queue::repository;
use crate::domain::dispatch::{Dispatch, SavedProgress};
use crate::domain::{Board, Failure, FailureKind, Item, Message, event_note, short_commit};
use crate::process;
use crate::store::{ArrivedProgress, ProgressElsewhere, Store, StoreError};

/// The lock of whoever changes the refs, the branches and the records of them. One does it for
/// all items.
const LOCK: &str = "saved-progress";

/// How far the work on an item at another Machine is saved here, for its details. `dispatch` is
/// the one that is not over, and `local` puts a time into words. `None` if the item is not there
/// and nothing of it is saved.
pub fn standing(
    elsewhere: &ProgressElsewhere,
    dispatch: Option<&Dispatch>,
    local: impl Fn(Timestamp) -> String,
) -> Option<Message> {
    let saved = match (&elsewhere.saved, dispatch) {
        (Some(saved), _) => {
            let at = local(saved.at);
            Some(if saved.changes.is_some() {
                Message::new("saved as of {}, with what was not committed", [at])
            } else if saved.changes_left_out {
                let machine = saved.machine.clone();
                let text = "saved as of {}; what was not committed is only on {}";
                Message::new(text, [at, machine])
            } else {
                Message::new("saved as of {}; everything was committed", [at])
            })
        }
        (None, Some(dispatch)) if dispatch.reported_at.is_some() => {
            Some(Message::new("nothing new since the last report", []))
        }
        (None, Some(dispatch)) if !dispatch.is_starting() => {
            Some(Message::new("nothing saved so far", []))
        }
        (None, _) => None,
    };
    let Some(machine) = &elsewhere.awaited_from else {
        return saved;
    };
    let awaited = Message::new("{} was asked for the rest", [machine.clone()]);
    Some(match saved {
        Some(saved) => Message::parts("{}; {}", vec![saved.into(), awaited.into()]),
        None => awaited,
    })
}

/// Start the process if there is something to do, and do not wait for it.
pub(super) fn begin(store: &Store) {
    // In a unit test, this is not the program. The tests call `keep` themselves.
    if cfg!(test) || !has_work(store).unwrap_or_default() || Alive::is_held(store, LOCK) {
        return;
    }
    // The next step tries again.
    let _ = process::begin_apart(&["hub", "keep-progress"]);
}

fn has_work(store: &Store) -> Result<bool, StoreError> {
    Ok(store.arrived_progress(None)?.iter().any(is_due)
        || !store.unsettled_progress()?.is_empty()
        || !store.progress_to_remove()?.is_empty())
}

fn is_due(arrived: &ArrivedProgress) -> bool {
    let problem = arrived.problem.as_ref();
    !arrived.is_unusable && problem.is_none_or(|problem| problem.wait(Timestamp::now()).is_zero())
}

/// Keep the commits of everything that has arrived, bring back the items that were taken back,
/// and remove the refs that nobody needs any more. Nothing happens if another process is at it.
pub fn keep(store: &mut Store) -> anyhow::Result<()> {
    let Some(_alive) = Alive::hold(store, LOCK)? else {
        return Ok(());
    };
    let mut seen: HashSet<(String, String)> = HashSet::new();
    loop {
        // More may have arrived meanwhile.
        let arrived = store.arrived_progress(None)?.into_iter();
        let id = |arrived: &ArrivedProgress| {
            let progress = &arrived.progress;
            (progress.dispatch.clone(), progress.tip().to_string())
        };
        let next = { arrived }.find(|it| is_due(it) && !seen.contains(&id(it)));
        let Some(next) = next else {
            break;
        };
        seen.insert(id(&next));
        save(store, &next)?;
    }
    let unsettled = store.unsettled_progress()?;
    for (item, progress) in &unsettled {
        settle(store, item, progress)?;
    }
    if !unsettled.is_empty() {
        // An item that was handed over may have waited for this.
        live_connection::wake(store);
    }
    remove_refs(store)
}

/// Remove the refs of the items that are Done or cancelled, or whose work was reported. It goes
/// on with the next step if another process is at it.
pub(super) fn remove(store: &mut Store) -> anyhow::Result<()> {
    if store.progress_to_remove()?.is_empty() {
        return Ok(());
    }
    match Alive::hold(store, LOCK)? {
        Some(_alive) => remove_refs(store),
        None => Ok(()),
    }
}

fn remove_refs(store: &mut Store) -> anyhow::Result<()> {
    for item in store.progress_to_remove()? {
        let board = store.board_of_item(item.id)?;
        // If the repository is gone, so is the ref.
        if let Some(repo) = board.as_ref().and_then(|board| repository(board).ok()) {
            forget(repo, Destination::Saved(&item.key))?;
        }
        store.progress_is_removed(item.id)?;
    }
    Ok(())
}

/// Put what is saved of items that were just taken back on their branches, as far as that is
/// possible, and say what has become of it, by their keys. Those about which there is nothing to
/// say are left out.
///
/// The items are taken back in any case. What does not work now is up to the next step, or in
/// the history of the item.
pub fn bring_back(store: &mut Store, items: &[Item]) -> Vec<(String, Message)> {
    // Most items were never at another Machine.
    let is_there = |item: &&Item| {
        let elsewhere = store
            .saved_progress(item.id)
            .is_ok_and(|saved| saved.is_some());
        elsewhere
            || store
                .arrived_progress(Some(item.id))
                .is_ok_and(|all| !all.is_empty())
    };
    let ids: Vec<i64> = items.iter().filter(is_there).map(|item| item.id).collect();
    if ids.is_empty() {
        return Vec::new();
    }
    try_to_bring_back(store, &ids).unwrap_or_default()
}

fn try_to_bring_back(store: &mut Store, ids: &[i64]) -> anyhow::Result<Vec<(String, Message)>> {
    let Some(_alive) = Alive::hold_in_turn(store, LOCK)? else {
        return Ok(Vec::new());
    };
    // It may have arrived only a moment ago.
    for id in ids {
        for arrived in store.arrived_progress(Some(*id))? {
            if !arrived.is_unusable {
                save(store, &arrived)?;
            }
        }
    }
    let mut brought = Vec::new();
    for (item, progress) in store.unsettled_progress()? {
        if ids.contains(&item.id)
            && let Some(note) = settle(store, &item, &progress)?
        {
            brought.push((item.key, note));
        }
    }
    Ok(brought)
}

/// Take the commits out of the file, and have the ref of the item refer to them. What goes wrong
/// is on record afterwards.
fn save(store: &mut Store, arrived: &ArrivedProgress) -> anyhow::Result<()> {
    match try_to_save(store, arrived) {
        Ok(()) => {
            if let Some(name) = &arrived.file {
                remove_file(store, name)?;
            }
        }
        Err(error) => {
            let is_unusable = matches!(
                error.downcast_ref(),
                Some(
                    BundleError::Damaged { .. }
                        | BundleError::NotABundle
                        | BundleError::OtherCommit { .. }
                        | BundleError::MissingCommits(_)
                )
            );
            let before = arrived.problem.as_ref();
            let text = format!("{error:#}");
            let kind = if is_unusable {
                FailureKind::Permanent
            } else {
                FailureKind::Temporary
            };
            let problem = Failure::after(before, Timestamp::now(), text, kind);
            store.progress_is_not_saved(&arrived.progress, &problem, is_unusable)?;
        }
    }
    Ok(())
}

fn try_to_save(store: &mut Store, arrived: &ArrivedProgress) -> anyhow::Result<()> {
    let ArrivedProgress { item, progress, .. } = arrived;
    let repo = repo_of(store, item)?;
    let files = Files::of(store)?;
    // Another message with the same content may have had its commits taken out already.
    let name = arrived.file.as_deref().filter(|name| files.has(name));
    let file = name.map(|name| (files.path(name), name));
    let bundle = file.as_ref().map(|(file, sha256)| Bundle { file, sha256 });
    let tip = progress.tip();
    take_out(&repo, bundle, tip, Keep::AsObjects)?;
    if progress.changes.is_some() {
        let parents = git(&repo, &["rev-parse", &format!("{tip}^@")])?;
        if line_of(&parents) != progress.commit {
            let expected = progress.commit.clone();
            let found = format!("something on top of {}", line_of(&parents));
            return Err(BundleError::OtherCommit { expected, found }.into());
        }
    }
    // That may have taken a while. If a newer one has arrived, that one gets its turn as well.
    let still = store.arrived_progress(Some(item.id))?;
    if !still.iter().any(|it| it.progress == *progress) {
        return Ok(());
    }
    // If the item is Done just now, the ref is still to be removed, which needs the lock.
    point(&repo, Destination::Saved(&item.key), tip)?;
    store.progress_is_saved(progress)?;
    Ok(())
}

/// There can be a new file every few minutes, so none stays longer than it is needed.
fn remove_file(store: &Store, name: &str) -> anyhow::Result<()> {
    if !store.files_of_messages()?.contains(name) {
        // If this fails, it goes after a day.
        let _ = fs::remove_file(Files::of(store)?.path(name));
    }
    Ok(())
}

fn repo_of(store: &Store, item: &Item) -> anyhow::Result<PathBuf> {
    let board = store.board_of_item(item.id)?;
    let board = board.ok_or_else(|| anyhow!("the board of {} is gone", item.key))?;
    Ok(repository(&board)?.to_path_buf())
}

/// Put what is saved of an item that was taken back on its branch, and record in the history what
/// has become of it. `None` if there is nothing to say, or if somebody has gone on with the item.
fn settle(
    store: &mut Store,
    item: &Item,
    progress: &SavedProgress,
) -> anyhow::Result<Option<Message>> {
    let Some(board) = store.board_of_item(item.id)? else {
        return Ok(None);
    };
    let branch = worktree_branch(&board, item);
    let reference = Destination::Saved(&item.key).reference();
    let placed = repository(&board)
        .map_err(anyhow::Error::from)
        .and_then(|repo| place(store, &board, item, repo, &branch, progress));
    let machine = progress.machine.clone();
    let is_on_branch = matches!(placed, Ok(Placed::OnBranch | Placed::Moved));
    let note = match placed {
        Ok(Placed::OnBranch | Placed::Moved) if progress.changes.is_some() => {
            let commit = short_commit(&progress.commit).to_string();
            let values = [machine, branch, commit, reference];
            Some(Message::new(event_note::PROGRESS_WITH_CHANGES, values))
        }
        Ok(Placed::Moved) => {
            let commit = short_commit(&progress.commit).to_string();
            let values = [machine, branch, commit];
            Some(Message::new(event_note::PROGRESS_ON_BRANCH, values))
        }
        Ok(Placed::OnBranch | Placed::Nothing) => None,
        Ok(Placed::Apart) => {
            let values = [machine, reference, branch];
            Some(Message::new(event_note::PROGRESS_APART, values))
        }
        Err(error) => {
            let values = [machine, reference, branch, format!("{error:#}")];
            Some(Message::new(event_note::PROGRESS_NOT_ON_BRANCH, values))
        }
    };
    let is_settled = store.progress_is_settled(progress, is_on_branch, note.as_ref())?;
    Ok(note.filter(|_| is_settled))
}

/// Where a commit is now that should be on the branch of an item.
enum Placed {
    /// It was there before.
    OnBranch,
    /// It is there now.
    Moved,
    /// It says nothing new, so no branch is needed for it.
    Nothing,
    /// The branch has commits that are not part of it.
    Apart,
}

fn place(
    store: &Store,
    board: &Board,
    item: &Item,
    repo: &Path,
    branch: &str,
    progress: &SavedProgress,
) -> anyhow::Result<Placed> {
    let commit = &progress.commit;
    match rev_parse(repo, &format!("refs/heads/{branch}")) {
        Some(tip) if tip == *commit => return Ok(Placed::OnBranch),
        Some(tip) if branch_is_merged(repo, &tip, commit)? => {}
        // Nothing is left out if the branch has all of it.
        Some(tip) if progress.changes.is_none() && branch_is_merged(repo, commit, &tip)? => {
            return Ok(Placed::OnBranch);
        }
        Some(_) => return Ok(Placed::Apart),
        // What was not committed belongs to a branch at this commit, even if nothing was.
        None if progress.changes.is_some() => {}
        None => {
            // Git resolves the Base Branch by whatever name it has.
            let base = item.base_branch.as_deref();
            let base = base.and_then(|base| rev_parse(repo, base));
            if let Some(base) = base
                && branch_is_merged(repo, commit, &base)?
            {
                return Ok(Placed::Nothing);
            }
        }
    }
    // It contains all that the branch had, so the warning about lost commits cannot come. The other
    // one can: changes in the worktree here that had gone to that Machine make place for what has
    // become of them there. They are kept too, see `earlier_work::sent_elsewhere`.
    move_branch(store, board, item, repo, commit)?;
    Ok(Placed::Moved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::bundle::tests::identify;
    use crate::service::moves::tests::new_item;

    fn git_run(repo: &Path, args: &[&str]) -> String {
        let output = git(repo, args).expect("git");
        let text = String::from_utf8(output).expect("utf-8");
        text.trim_end().to_string()
    }

    /// A repository on `main` with one commit, which is returned.
    fn repository(dir: &Path) -> String {
        std::fs::create_dir_all(dir).expect("mkdir");
        git_run(dir, &["init", "-q", "-b", "main"]);
        identify(dir);
        std::fs::write(dir.join("one"), "work\n").expect("write");
        git_run(dir, &["add", "."]);
        git_run(dir, &["commit", "-q", "-m", "one"]);
        git_run(dir, &["rev-parse", "HEAD"])
    }

    /// A commit on `main` that the Base Branch does not have.
    fn later_work(dir: &Path) -> String {
        std::fs::write(dir.join("two"), "more\n").expect("write");
        git_run(dir, &["add", "."]);
        git_run(dir, &["commit", "-q", "-m", "two"]);
        git_run(dir, &["rev-parse", "HEAD"])
    }

    /// Where saved progress goes, with the Base Branch at `reference` and the progress at
    /// `commit`. Returns what became of it and the repository.
    fn placed(base: &str, reference: &str, progress_in_base: bool) -> (Placed, String, String) {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = dir.path().join("repo");
        let first = repository(&repo);
        let commit = if progress_in_base {
            first.clone()
        } else {
            later_work(&repo)
        };
        git_run(&repo, &["update-ref", reference, &first]);
        let mut store = Store::open_in_memory().expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", Some(&repo))
            .expect("board");
        let item = store
            .create_item(board.id, &new_item("work"), None)
            .expect("item");
        let item = Item {
            base_branch: Some(base.to_string()),
            ..item
        };
        let progress = SavedProgress {
            item_id: item.id,
            dispatch: "d-1".to_string(),
            machine: "mini".to_string(),
            at: Timestamp::now(),
            commit: commit.clone(),
            changes: None,
            changes_left_out: false,
            last: false,
        };
        let branch = worktree_branch(&board, &item);
        let placed = place(&store, &board, &item, &repo, &branch, &progress)
            .unwrap_or_else(|error| panic!("{base}: {error:#}"));
        let tip = rev_parse(&repo, &format!("refs/heads/{branch}"));
        (placed, commit, tip.unwrap_or_default())
    }

    /// Progress that the Base Branch already has is not put on the branch. Git resolves the
    /// Base Branch as a local branch, a remote-tracking branch or a tag.
    #[test]
    fn progress_in_the_base_branch_is_not_put_on_a_branch() {
        for (base, reference) in [
            ("main", "refs/heads/main"),
            ("origin/main", "refs/remotes/origin/main"),
            ("v1", "refs/tags/v1"),
        ] {
            let (result, _, tip) = placed(base, reference, true);
            assert!(matches!(result, Placed::Nothing), "{base}");
            assert_eq!(tip, "", "{base}: a branch was created");
        }
    }

    /// Progress that the Base Branch does not have goes on the branch, also when the Base
    /// Branch is a remote-tracking branch or a tag.
    #[test]
    fn progress_outside_the_base_branch_goes_on_the_branch() {
        for (base, reference) in [
            ("main", "refs/heads/main"),
            ("origin/main", "refs/remotes/origin/main"),
            ("v1", "refs/tags/v1"),
        ] {
            let (result, commit, tip) = placed(base, reference, false);
            assert!(matches!(result, Placed::Moved), "{base}");
            assert_eq!(tip, commit, "{base}");
        }
    }
}
