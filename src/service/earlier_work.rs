//! Earlier Work: what somebody has done on an item before it is started again. That is what its
//! branch has and the Base Branch lacks, and the changes that nobody has committed yet.
//!
//! On the Main Machine, those changes are in the worktree of the item, or they have come back from
//! another Machine and are [saved](saved_changes). [`EarlierWork::find`] looks for both. The agent
//! that starts next goes on with them, wherever that is: here they are [put into the
//! worktree](EarlierWork::restore), and another Machine gets [all of it](EarlierWork::hand_over)
//! and [takes it over](EarlierWork::take_over).
//!
//! Changes travel as a commit on top of the branch, [a snapshot](super::snapshot). It is never on
//! the branch, so they arrive as what they are: not committed. Nothing in here loses anything.
//! Whatever is in the way is kept in a reference first, and the human and the agent hear where.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail, ensure};

use super::bundle::{Destination, git, line_of, without_hooks};
use super::dod::is_clean;
use super::finalize::{branch_is_merged, rev_parse, shell_word};
use super::incoming::move_branch;
use super::prepare::{is_free, split_paths};
use super::snapshot::{git_path, in_repository};
use super::start::worktree_branch;
use super::worktree::{guard_worktree_place, item_worktree_path};
use crate::config::AgentLanguage;
use crate::domain::dispatch::{Base, Continue};
use crate::domain::{Board, EventKind, Item, Message, event_note};
use crate::store::{Store, StoreError};

/// What there is of an item before its next agent starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EarlierWork {
    /// The other Machine where somebody has worked on it last. `None` for this computer.
    from: Option<String>,
    branch: String,
    /// The commit that the branch is at.
    commit: String,
    /// Whether the branch has anything that the Base Branch lacks.
    has_commits: bool,
    uncommitted: Uncommitted,
    /// What is still in the worktree although it has gone to another Machine, which has gone on
    /// with it. The `uncommitted` changes take its place.
    outdated: Option<String>,
    /// Whether the item has no worktree yet, so that nobody can have changed anything in it.
    needs_worktree: bool,
    /// The reference of other work on the item, which the agent does not find in its worktree.
    other: Option<String>,
}

/// Where the changes are that nobody has committed.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Uncommitted {
    None,
    /// In the worktree of the item, which is here.
    InWorktree(PathBuf),
    /// In a commit on top of the branch.
    Saved(String),
}

impl EarlierWork {
    /// Commits and changes that were made at the Machine `from`.
    #[cfg(test)]
    pub(super) fn for_brief(from: Option<&str>) -> Self {
        Self {
            from: from.map(str::to_string),
            branch: "scrum/demo/s-7".to_string(),
            commit: "abc".to_string(),
            has_commits: true,
            uncommitted: Uncommitted::Saved("def".to_string()),
            outdated: None,
            needs_worktree: false,
            other: None,
        }
    }

    /// What there is of `item` on this computer. `None` if the next agent begins from scratch.
    ///
    /// `base` is where the work is merged in the end.
    pub(super) fn find(
        store: &Store,
        board: &Board,
        item: &Item,
        repo: &Path,
        base: &str,
    ) -> anyhow::Result<Option<Self>> {
        Self::find_in_checkout(store, board, item, repo, base, None)
    }

    /// [`Self::find`], with `checkout` where the branch of the item is checked out if it is not
    /// its own worktree: the main checkout, when that is on the branch.
    pub(super) fn find_in_checkout(
        store: &Store,
        board: &Board,
        item: &Item,
        repo: &Path,
        base: &str,
        checkout: Option<&Path>,
    ) -> anyhow::Result<Option<Self>> {
        let branch = worktree_branch(board, item);
        let Some(commit) = rev_parse(repo, &format!("refs/heads/{branch}")) else {
            return Ok(None);
        };
        let has_commits = !branch_is_merged(repo, &commit, base)?;
        let worktree = match checkout {
            Some(checkout) => Some(checkout.to_path_buf()),
            None => item_worktree_path(board, item).filter(|path| path.is_dir()),
        };
        let saved = saved_changes(repo, &item.key, &commit)?.filter(|saved| {
            // They were in there before. Somebody may have thrown them away since.
            let restored = worktree.as_deref().and_then(restored);
            restored.as_ref() != Some(saved)
        });

        let mut found = Self {
            from: last_machine(store, item)?,
            branch,
            commit,
            has_commits,
            uncommitted: match &saved {
                Some(saved) => Uncommitted::Saved(saved.clone()),
                None => Uncommitted::None,
            },
            outdated: None,
            needs_worktree: worktree.is_none(),
            other: None,
        };
        if let Some(worktree) = worktree
            && !is_clean(&worktree)?
        {
            let own = match &saved {
                Some(_) => in_repository(&worktree)?,
                None => None,
            };
            match (saved, own) {
                (Some(_), None) => {}
                (Some(_), Some(own)) if has_gone(&worktree, &item.key, &own)? => {
                    found.outdated = Some(own);
                }
                (Some(saved), Some(own)) => {
                    let is_same = tree_of(repo, &saved)? == tree_of(repo, &own)?;
                    found.other = (!is_same).then(|| saved_reference(&item.key));
                    found.uncommitted = Uncommitted::InWorktree(worktree);
                }
                (None, _) => found.uncommitted = Uncommitted::InWorktree(worktree),
            }
        }
        let is_any = found.has_commits || found.uncommitted != Uncommitted::None;
        Ok(is_any.then_some(found))
    }

    /// Put the changes into `worktree`, which is on the branch, as if they had never been
    /// anywhere else. Nothing happens if they are there already.
    pub(super) fn restore(&mut self, worktree: &Path) -> anyhow::Result<()> {
        let Uncommitted::Saved(changes) = &self.uncommitted else {
            return Ok(());
        };
        let is_free = self.needs_worktree || is_clean(worktree)?;
        if !is_free {
            let own = in_repository(worktree)?;
            match own.filter(|own| self.outdated.as_ref() == Some(own)) {
                Some(own) => replace(worktree, &own, &self.commit)?,
                None => bail!(
                    "somebody is changing files in {}; start it once more when they are done",
                    worktree.display()
                ),
            }
        }
        guard_ignored(worktree, &self.commit, changes)?;
        // Only the files: what the index has would be a commit in the making.
        let source = format!("--source={changes}");
        run(worktree, &["restore", &source, "--worktree", "--", ":/"])
            .context("put the uncommitted changes into the worktree")?;
        // At worst, they come back once more after somebody has thrown them away.
        let _ = restored_file(worktree).and_then(|file| Ok(fs::write(file, changes)?));
        self.uncommitted = Uncommitted::InWorktree(worktree.to_path_buf());
        Ok(())
    }

    /// Where it has left the Base Branch, which is at `base` now.
    pub(super) fn base(&self, repo: &Path, base: Base) -> anyhow::Result<Base> {
        let common = git(repo, &["merge-base", &self.commit, &base.commit])
            .with_context(|| format!("look for where {} left {}", self.branch, base.branch))?;
        Ok(Base {
            commit: line_of(&common),
            ..base
        })
    }

    /// All of it for another Machine, and the reference that has it. The worktree stays as it is.
    /// `here` is what the others call this computer.
    pub(super) fn hand_over(
        &self,
        repo: &Path,
        key: &str,
        here: &str,
    ) -> anyhow::Result<(Continue, String)> {
        let changes = match &self.uncommitted {
            Uncommitted::None => None,
            Uncommitted::Saved(changes) => Some(changes.clone()),
            Uncommitted::InWorktree(worktree) => in_repository(worktree)
                .with_context(|| format!("take along the changes in {}", worktree.display()))?,
        };
        if let Some(changes) = &changes {
            ensure!(
                parents_of(repo, changes)? == [self.commit.as_str()],
                "somebody has just committed to {}; start it once more when they are done",
                self.branch
            );
        }
        let continues = Continue {
            from: self.from.clone().unwrap_or_else(|| here.to_string()),
            commit: self.commit.clone(),
            changes,
        };
        let reference = outgoing_reference(key);
        point(repo, &reference, continues.newest())?;
        Ok((continues, reference))
    }

    /// Have the branch of `item`, which the Main Machine has sent, where that says, and keep what
    /// only this computer has. The commits are here already. The changes have to be
    /// [restored](Self::restore) once there is a worktree.
    pub(super) fn take_over(
        store: &mut Store,
        board: &Board,
        item: &Item,
        repo: &Path,
        continues: &Continue,
        base: &str,
    ) -> anyhow::Result<Self> {
        let Continue {
            from,
            commit,
            changes,
        } = continues;
        if let Some(changes) = changes {
            ensure!(
                parents_of(repo, changes)? == [commit.as_str()],
                "the changes that came with it do not belong to its branch"
            );
        }
        let branch = worktree_branch(board, item);
        guard_worktree_place(store, repo, item, &branch)?;
        let worktree = item_worktree_path(board, item).filter(|path| path.is_dir());
        let mut taken = Self {
            from: Some(from.clone()),
            commit: commit.clone(),
            has_commits: !branch_is_merged(repo, commit, base)?,
            uncommitted: match changes {
                Some(changes) => Uncommitted::Saved(changes.clone()),
                None => Uncommitted::None,
            },
            outdated: None,
            needs_worktree: worktree.is_none(),
            other: None,
            branch,
        };
        let tip = rev_parse(repo, &format!("refs/heads/{}", taken.branch));
        let own = match &worktree {
            Some(worktree) => in_repository(worktree)?,
            None => None,
        };

        // An earlier attempt to start it may have come this far.
        let has_changes = match (&own, changes) {
            (Some(own), Some(changes)) => tree_of(repo, own)? == tree_of(repo, changes)?,
            _ => false,
        };
        if has_changes
            && tip.as_ref() == Some(commit)
            && let Some(worktree) = worktree
        {
            taken.uncommitted = Uncommitted::InWorktree(worktree);
            return Ok(taken);
        }

        let is_lost = match &own {
            Some(own) => !has_changes && tree_of(repo, own)? != tree_of(repo, commit)?,
            None => false,
        };
        let lost = match &tip {
            // Its parent is the tip, so this is all there is.
            Some(_) if is_lost => own.clone(),
            Some(tip) if !branch_is_merged(repo, tip, commit)? => Some(tip.clone()),
            _ => None,
        };
        if let Some(lost) = lost {
            taken.other = Some(keep(store, board, item, repo, &lost)?);
        }
        match (&worktree, &own) {
            (Some(worktree), Some(own)) => replace(worktree, own, commit)?,
            _ => {
                if let Some((worktree, tip)) = worktree.as_ref().zip(tip.as_ref()) {
                    guard_ignored(worktree, tip, commit)?;
                }
                move_branch(store, board, item, repo, commit)?;
            }
        }
        Ok(taken)
    }

    /// What the human has to know about it.
    pub(super) fn message(&self, key: &str) -> Message {
        let template = match (self.has_commits, &self.uncommitted) {
            (true, Uncommitted::None) => GOES_ON_WITH_COMMITS,
            (true, _) => GOES_ON_WITH_ALL,
            (false, _) => GOES_ON_WITH_CHANGES,
        };
        Message::new(template, [key.to_string(), self.branch.clone()])
    }

    /// The reference of other work on the item, which the next agent does not have.
    pub(super) fn other(&self) -> Option<&str> {
        self.other.as_deref()
    }

    /// What the brief says about it. `base` is what the agent calls the Base Branch.
    pub(super) fn brief_section(&self, base: &str, language: &AgentLanguage) -> String {
        let zh = language.is_chinese();
        let base = shell_word(base);
        let has_changes = self.uncommitted != Uncommitted::None;
        let place = match (&self.from, zh) {
            (Some(machine), true) => format!("机器 `{machine}` "),
            (Some(machine), false) => format!("the machine `{machine}`"),
            (None, true) => "这台电脑".to_string(),
            (None, false) => "this computer".to_string(),
        };
        let what = match (self.has_commits, has_changes, zh) {
            (true, true, true) => {
                "提交在当前检出的分支上；没有提交的改动在这个 worktree 里，仍然没有提交"
            }
            (true, false, true) => "提交在当前检出的分支上",
            (false, _, true) => "改动在这个 worktree 里，还没有提交",
            (true, true, false) => {
                "What it has committed is on the branch that is checked out here, and what it had \
                 not committed yet is in this worktree, still uncommitted"
            }
            (true, false, false) => {
                "What it has committed is on the branch that is checked out here"
            }
            (false, _, false) => "What it has done is in this worktree, not committed yet",
        };
        let mut section = if zh {
            format!(
                "已有的进度：之前的 Agent 在{place}上已经做过一部分。{what}。\
                 先用 `git log {base}..HEAD`、`git status` 和 `git diff HEAD` 看清楚已经做了什么，\
                 再接着做，不要从头来。\n\n"
            )
        } else {
            format!(
                "Earlier work: an agent has already done a part of this item, on {place}. {what}. \
                 Look at it first, with `git log {base}..HEAD`, `git status` and `git diff HEAD`, \
                 and then go on from there instead of starting over.\n\n"
            )
        };
        if let Some(other) = &self.other {
            let other_word = shell_word(other);
            section.push_str(&if zh {
                format!(
                    "这个工作项还有另一份内容，不在这个 worktree 里，保存在 `{other}`。\
                     用 `git log {base}..{other_word}` 和 `git diff HEAD {other_word}` 查看，\
                     还需要的就拿过来，没有拿过来的写进完工总结。\n\n"
                )
            } else {
                format!(
                    "There is other work on this item, which is not in this worktree. It is kept \
                     at `{other}`: see `git log {base}..{other_word}` and `git diff HEAD {other_word}`, \
                     take over what is still needed, and say in your summary what you left \
                     out.\n\n"
                )
            });
        }
        section
    }
}

pub const GOES_ON_WITH_COMMITS: &str = "{} goes on with the commits on {}";
pub const GOES_ON_WITH_CHANGES: &str = "{} goes on with the uncommitted changes on {}";
pub const GOES_ON_WITH_ALL: &str = "{} goes on with the commits and the uncommitted changes on {}";

/// Where changes of an item are that are not committed yet and have come back from another Machine.
pub(super) fn saved_reference(key: &str) -> String {
    Destination::Saved(key).reference()
}

/// Where that is which has gone to another Machine the last time.
fn outgoing_reference(key: &str) -> String {
    format!("refs/scrum/outgoing/{}", key.to_ascii_lowercase())
}

/// The commit with the saved changes of an item whose branch is at `tip`. `None` if there are
/// none, or if they belong to what the branch was at another time.
fn saved_changes(repo: &Path, key: &str, tip: &str) -> anyhow::Result<Option<String>> {
    let Some(saved) = rev_parse(repo, &saved_reference(key)) else {
        return Ok(None);
    };
    let belongs = parents_of(repo, &saved)? == [tip];
    let is_any = belongs && tree_of(repo, &saved)? != tree_of(repo, tip)?;
    Ok(is_any.then_some(saved))
}

/// If all that `worktree` holds besides a commit has gone to another Machine, a snapshot of it and
/// the reference that has it. So it may make place for what comes back from there.
pub(super) fn sent_elsewhere(
    worktree: &Path,
    key: &str,
) -> anyhow::Result<Option<(String, String)>> {
    let sent = outgoing_reference(key);
    if rev_parse(worktree, &sent).is_none() {
        return Ok(None);
    }
    match in_repository(worktree)? {
        Some(own) if has_gone(worktree, key, &own)? => Ok(Some((own, sent))),
        _ => Ok(None),
    }
}

fn has_gone(repo: &Path, key: &str, own: &str) -> anyhow::Result<bool> {
    match rev_parse(repo, &outgoing_reference(key)) {
        Some(sent) => Ok(tree_of(repo, &sent)? == tree_of(repo, own)?),
        None => Ok(false),
    }
}

/// Nobody goes on with the item any more. What has gone to another Machine is merged.
pub(super) fn forget(repo: &Path, key: &str) {
    let _ = run(repo, &["update-ref", "-d", &outgoing_reference(key)]);
}

/// The other Machine where an agent has started on the item last.
fn last_machine(store: &Store, item: &Item) -> Result<Option<String>, StoreError> {
    let events = store.events_for_item(item.id)?;
    let started = events.iter().rfind(|event| event.is(EventKind::Started));
    let note = started.and_then(|event| event.note.as_deref());
    let started_on = note
        .and_then(|note| EventKind::Started.read_note(note))
        .filter(|note| note.template == event_note::STARTED_ON);
    Ok(started_on.and_then(|note| Some(note.values.get(1)?.to_string())))
}

/// Keep `commit`, which only this computer has, and have the history say where.
fn keep(
    store: &mut Store,
    board: &Board,
    item: &Item,
    repo: &Path,
    commit: &str,
) -> anyhow::Result<String> {
    let key = item.key.to_ascii_lowercase();
    let reference = format!("refs/scrum/kept/{key}-{}", &commit[..8]);
    point(repo, &reference, commit)?;
    let note = Message::new(event_note::OWN_WORK_KEPT, [reference.clone()]).to_string();
    // The start may have failed after that, and this is the next one.
    let events = store.events_for_item(item.id)?;
    let is_known = |note: &str| {
        let mut kept = events.iter().filter(|it| it.is(EventKind::OwnWorkKept));
        kept.any(|event| event.note.as_deref() == Some(note))
    };
    if !is_known(&note) {
        store.record_item_event(board.id, &item.key, EventKind::OwnWorkKept, Some(&note))?;
    }
    Ok(reference)
}

/// Have `worktree` and its branch at the commit `to`, instead of what is in there now. All of that
/// is in the snapshot `own`. This fails if anybody changes a file at this very moment, or if one
/// that Git ignores is in the way.
pub(super) fn replace(worktree: &Path, own: &str, to: &str) -> anyhow::Result<()> {
    guard_ignored(worktree, own, to)?;
    let context = || format!("bring {} to {to}", worktree.display());
    run(worktree, &["read-tree", own]).with_context(context)?;
    // Otherwise every file counts as changed that Git has not compared yet.
    run(worktree, &["update-index", "-q", "--refresh"]).with_context(context)?;
    run(worktree, &["read-tree", "-m", "-u", own, to]).with_context(context)?;
    run(worktree, &["reset", "--quiet", "--soft", to]).with_context(context)?;
    Ok(())
}

/// Refuse to bring `worktree` from the commit `from` to the commit `to` if a new file would take the
/// place of one that Git ignores. No snapshot has those, and Git would overwrite them.
fn guard_ignored(worktree: &Path, from: &str, to: &str) -> anyhow::Result<()> {
    let added = ["--name-only", "-z", "--no-renames", "--diff-filter=A"];
    let added = git(
        worktree,
        &[&["diff-tree", "-r"], &added[..], &[from, to]].concat(),
    )?;
    match split_paths(&added).find(|path| !is_free(worktree, path)) {
        Some(path) => bail!(
            "{} is in the way in {}, where Git ignores it; move it away",
            path.display(),
            worktree.display()
        ),
        None => Ok(()),
    }
}

/// The file that says which saved changes were put into `worktree` before. It goes away with that.
fn restored_file(worktree: &Path) -> anyhow::Result<PathBuf> {
    git_path(worktree, "scrum-restored")
}

fn restored(worktree: &Path) -> Option<String> {
    fs::read_to_string(restored_file(worktree).ok()?).ok()
}

pub(super) fn tree_of(repo: &Path, commit: &str) -> anyhow::Result<String> {
    let tree = git(
        repo,
        &["rev-parse", "--verify", &format!("{commit}^{{tree}}")],
    )?;
    Ok(line_of(&tree))
}

fn parents_of(repo: &Path, commit: &str) -> anyhow::Result<Vec<String>> {
    let line = git(repo, &["rev-list", "--parents", "--max-count=1", commit])?;
    let line = line_of(&line);
    Ok(line.split(' ').skip(1).map(str::to_string).collect())
}

fn point(repo: &Path, reference: &str, commit: &str) -> anyhow::Result<()> {
    run(repo, &["update-ref", "--no-deref", reference, commit])
}

/// Git without the hooks of the user. An editor may lock the index for a moment.
fn run(checkout: &Path, args: &[&str]) -> anyhow::Result<()> {
    let settings = without_hooks(checkout);
    let settings = settings.iter().map(String::as_str);
    let args: Vec<&str> = settings.chain(args.iter().copied()).collect();
    super::finalize::git_once_unlocked(checkout, &args)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::time::{Duration, SystemTime};

    use crate::service::bundle::tests::{branches, commit, git, identify, path, shell};
    use crate::service::moves::tests::new_item;

    const BRANCH: &str = "scrum/demo/s-1";
    const SAVED: &str = "refs/scrum/saved/s-1";

    #[test]
    fn the_brief_has_the_agent_say_what_it_leaves_out_of_other_work() {
        for (language, rule) in [
            (
                AgentLanguage::English,
                "take over what is still needed, and say in your summary what you left out.",
            ),
            (
                AgentLanguage::Chinese,
                "还需要的就拿过来，没有拿过来的写进完工总结。",
            ),
        ] {
            let mut earlier = EarlierWork::for_brief(None);
            let without = earlier.brief_section("main", &language);
            assert!(!without.contains(rule), "{without}");
            earlier.other = Some("refs/scrum/kept/s-7-abc".to_string());
            let section = earlier.brief_section("main", &language);
            assert!(section.contains(rule), "{section}");
        }
    }

    /// A computer with the item S-1, whose branch has the commit `one` and is checked out in
    /// `worktree`.
    struct Here {
        _dir: tempfile::TempDir,
        repo: PathBuf,
        worktree: PathBuf,
        store: Store,
        board: Board,
        item: Item,
    }

    impl Here {
        fn new() -> Self {
            let dir = tempfile::tempdir().expect("tempdir");
            let [repo, worktree] = ["repo", "worktree"].map(|name| dir.path().join(name));
            fs::create_dir(&repo).expect("mkdir");
            git(&repo, &["init", "-q", "-b", "main"]);
            identify(&repo);
            fs::write(repo.join(".gitignore"), "*.log\n").expect("write");
            for name in ["edited", "removed"] {
                fs::write(repo.join(name), "as it was\n").expect("write");
            }
            git(&repo, &["add", "--all"]);
            commit(&repo, "first");
            let add = ["worktree", "add", "-q", "-b", BRANCH, path(&worktree)];
            git(&repo, &add);
            commit(&worktree, "one");

            let mut store = Store::open_in_memory().expect("store");
            let board = store.get_or_create_board("demo", "Demo", Some(&repo));
            let board = board.expect("board");
            let item = store.create_item(board.id, &new_item("work"), None);
            let item = item.expect("item");
            let recorded = store.record_worktree(item.id, &worktree);
            recorded.expect("the board has created it");
            Self {
                _dir: dir,
                repo,
                worktree,
                store,
                board,
                item,
            }
        }

        fn tip(&self) -> String {
            git(&self.repo, &["rev-parse", BRANCH])
        }

        fn write(&self, name: &str, text: &str) {
            fs::write(self.worktree.join(name), text).expect("write");
        }

        fn read(&self, name: &str) -> String {
            fs::read_to_string(self.worktree.join(name)).expect("read")
        }

        fn uncommitted(&self) -> String {
            git(&self.worktree, &["status", "--porcelain"])
        }

        /// Have everything in the worktree as in its commit.
        fn throw_away(&self) {
            git(&self.worktree, &["reset", "-q", "--hard"]);
            git(&self.worktree, &["clean", "-q", "-d", "--force"]);
            assert_eq!(self.uncommitted(), "");
        }

        /// What another Machine has given back: its uncommitted changes to `edited`, on top of
        /// the branch as it is now. The worktree is clean then.
        fn save(&self, text: &str) -> String {
            self.throw_away();
            self.write("edited", text);
            let saved = in_repository(&self.worktree).expect("a snapshot");
            let saved = saved.expect("a change");
            git(&self.repo, &["update-ref", SAVED, &saved]);
            self.throw_away();
            saved
        }

        fn find(&self) -> Option<EarlierWork> {
            let base = "refs/heads/main";
            let found = EarlierWork::find(&self.store, &self.board, &self.item, &self.repo, base);
            found.expect("look for it")
        }

        /// What every start here does.
        fn restore(&self) -> EarlierWork {
            let mut found = self.find().expect("some work");
            found.restore(&self.worktree).expect("restore");
            found
        }

        fn take_over(&mut self, commit: &str, changes: Option<&str>) -> EarlierWork {
            let continues = Continue {
                from: "air".to_string(),
                commit: commit.to_string(),
                changes: changes.map(str::to_string),
            };
            let (store, board, item) = (&mut self.store, &self.board, &self.item);
            let taken = EarlierWork::take_over(store, board, item, &self.repo, &continues, "main");
            let mut taken = taken.expect("take over");
            if self.worktree.is_dir() {
                taken.restore(&self.worktree).expect("restore");
            }
            taken
        }

        fn kept(&self) -> Vec<String> {
            let events = self.store.events_for_item(self.item.id).expect("history");
            let kept = events.iter().filter(|it| it.is(EventKind::OwnWorkKept));
            kept.map(|event| event.note.clone().expect("a note"))
                .collect()
        }
    }

    /// Everything that can be uncommitted, some of it staged.
    fn change_everything(here: &Here) {
        here.write("edited", "staged\n");
        here.write("new", "new\n");
        git(&here.worktree, &["add", "edited"]);
        here.write("edited", "and edited again\n");
        fs::remove_file(here.worktree.join("removed")).expect("remove");
        here.write("ignored.log", "a secret\n");
    }

    #[test]
    fn a_snapshot_has_all_changes_and_leaves_the_worktree_as_it_is() {
        let here = Here::new();
        assert_eq!(in_repository(&here.worktree).expect("a snapshot"), None);
        here.write("ignored.log", "a secret\n");
        assert_eq!(in_repository(&here.worktree).expect("a snapshot"), None);

        change_everything(&here);
        let (status, tip) = (here.uncommitted(), here.tip());
        // Every hook that Git could run for any of this.
        let ran = here.repo.join("ran");
        let hooks = here.repo.join(".git/hooks");
        fs::create_dir_all(&hooks).expect("mkdir");
        for hook in [
            "pre-commit",
            "prepare-commit-msg",
            "commit-msg",
            "post-commit",
            "post-index-change",
            "reference-transaction",
        ] {
            let note = format!("#!/bin/sh\necho {hook} >> '{}'\n", ran.display());
            crate::test_fake::write_fake(hooks.join(hook), &note);
        }
        let index = git_path(&here.worktree, "index").expect("the index");
        let before = fs::read(&index).expect("read");
        let first = in_repository(&here.worktree).expect("a snapshot");
        let first = first.expect("changes");
        assert!(!ran.exists(), "{}", fs::read_to_string(&ran).expect("ran"));
        assert_eq!(fs::read(&index).expect("read"), before);
        assert_eq!((here.uncommitted(), here.tip()), (status, tip.clone()));

        assert_eq!(parents_of(&here.repo, &first).expect("look up"), [tip]);
        let has = |name: &str| git(&here.repo, &["show", &format!("{first}:{name}")]);
        assert_eq!(has("edited"), "and edited again");
        let files = git(&here.repo, &["ls-tree", "--name-only", &first]);
        assert_eq!(files, ".gitignore\nedited\nfirst\nnew\none");
        // Whoever looks at it twice must not take it for something new.
        let _ = fs::remove_file(&ran);
        let again = in_repository(&here.worktree).expect("a snapshot");
        assert_eq!(again, Some(first.clone()));
        let author = git(&here.repo, &["show", "-s", "--format=%an %cn", &first]);
        assert_eq!(author, "herdr-scrum herdr-scrum");
        assert!(!ran.exists(), "{}", fs::read_to_string(&ran).expect("ran"));
    }

    /// The file has the size and the date that the index says, and still Git has to look at what
    /// is in it, see `copy_index` in `held_index`. This sets the dates, so that it happens on every
    /// computer.
    #[test]
    fn a_change_in_the_same_second_is_in_the_snapshot() {
        let here = Here::new();
        let edited = here.worktree.join("edited");
        let index = git_path(&here.worktree, "index").expect("the index");
        let second = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let set_date = |path: &Path| {
            let file = fs::File::options().write(true).open(path).expect("open");
            file.set_modified(second).expect("set the date");
        };
        // Nobody can set the other date of a file, and the next second may begin meanwhile.
        git(&here.repo, &["config", "core.trustctime", "false"]);
        // The index says when the file was changed last. It is from the same second.
        set_date(&edited);
        git(&here.worktree, &["update-index", "--refresh"]);
        set_date(&index);
        assert_eq!(here.read("edited").len(), "from here\n".len());
        here.write("edited", "from here\n");
        set_date(&edited);

        let snapshot = in_repository(&here.worktree).expect("a snapshot");

        let snapshot = snapshot.expect("a change");
        let changed = git(&here.repo, &["show", &format!("{snapshot}:edited")]);
        assert_eq!(changed, "from here");
    }

    #[test]
    fn saved_changes_come_back_uncommitted_and_only_once() {
        let here = Here::new();
        change_everything(&here);
        let saved = in_repository(&here.worktree).expect("a snapshot");
        git(&here.repo, &["update-ref", SAVED, &saved.expect("changes")]);
        here.throw_away();
        // A hook of the user has nothing to do with it.
        let hooks = here.repo.join(".git/hooks");
        fs::create_dir_all(&hooks).expect("mkdir");
        let hook = hooks.join("post-checkout");
        crate::test_fake::write_fake(&hook, "#!/bin/sh\ntouch hook-ran\n");

        let found = here.restore();
        assert_eq!(here.uncommitted(), " M edited\n D removed\n?? new");
        assert_eq!(here.read("edited"), "and edited again\n");
        assert!(found.other().is_none());
        assert_eq!(
            found.message("S-1").to_string(),
            "S-1 goes on with the commits and the uncommitted changes on scrum/demo/s-1"
        );

        // The next start finds them there. If somebody has thrown them away, that counts.
        assert_eq!(here.restore().other(), None);
        here.write("edited", "gone on\n");
        assert_eq!(here.restore().other(), None);
        assert_eq!(here.read("edited"), "gone on\n");
        here.throw_away();
        here.restore();
        assert_eq!(here.uncommitted(), "");
        // Another worktree has never had them.
        git(
            &here.repo,
            &["worktree", "remove", "--force", path(&here.worktree)],
        );
        let mut found = here.find().expect("some work");
        git(
            &here.repo,
            &["worktree", "add", "-q", path(&here.worktree), BRANCH],
        );
        found.restore(&here.worktree).expect("restore");
        assert_eq!(here.read("edited"), "and edited again\n");
    }

    #[test]
    fn saved_changes_only_count_on_top_of_the_branch() {
        let here = Here::new();
        here.save("of the first commit\n");
        commit(&here.worktree, "two");
        let found = here.restore();
        assert_eq!(here.uncommitted(), "");
        assert_eq!(found.uncommitted, Uncommitted::None);

        // A commit without any change, and one that is no snapshot at all.
        git(&here.repo, &["update-ref", SAVED, BRANCH]);
        assert_eq!(here.find().expect("work").uncommitted, Uncommitted::None);
        let tree = format!("{BRANCH}^{{tree}}");
        let empty = ["commit-tree", &tree, "-p", BRANCH, "-m", "empty"];
        let empty = git(&here.repo, &empty);
        git(&here.repo, &["update-ref", SAVED, &empty]);
        assert_eq!(here.find().expect("work").uncommitted, Uncommitted::None);
    }

    #[test]
    fn changes_in_the_worktree_are_never_overwritten() {
        let here = Here::new();
        let saved = here.save("from the other machine\n");
        here.write("edited", "from here\n");
        let found = here.restore();
        assert_eq!(here.read("edited"), "from here\n");
        assert_eq!(found.other(), Some(SAVED));
        let brief = found.brief_section("main", &AgentLanguage::English);
        assert!(brief.contains("`git diff HEAD refs/scrum/saved/s-1`"));

        // Somebody writes something between the look and the start.
        here.throw_away();
        let mut found = here.find().expect("some work");
        here.write("edited", "just now\n");
        let refused = found.restore(&here.worktree).expect_err("refused");
        assert!(refused.to_string().contains("somebody is changing files"));
        assert_eq!(here.read("edited"), "just now\n");

        // It is not a second copy if both are the same.
        here.write("edited", "from the other machine\n");
        assert_eq!(here.restore().other(), None);
        assert_eq!(git(&here.repo, &["rev-parse", SAVED]), saved);
    }

    /// The other Machine has gone on from the changes that were here, and they still are.
    #[test]
    fn what_has_come_back_takes_the_place_of_what_was_sent() {
        let here = Here::new();
        let newer = here.save("further\n");
        here.write("edited", "begun\n");
        here.write("new", "begun\n");
        git(&here.repo, &["update-ref", "-d", SAVED]);
        let work = here.find().expect("some work");
        let (sent, reference) = work.hand_over(&here.repo, "S-1", "mac").expect("send");
        assert_eq!((sent.from.as_str(), &sent.commit), ("mac", &here.tip()));
        let sent = sent.changes.expect("changes");
        assert_eq!(git(&here.repo, &["rev-parse", &reference]), sent);
        assert_eq!(here.read("edited"), "begun\n");

        git(&here.repo, &["update-ref", SAVED, &newer]);
        let found = here.restore();
        assert_eq!(here.read("edited"), "further\n");
        assert_eq!(here.uncommitted(), " M edited");
        assert_eq!(found.other(), None);

        // With anything more in there, it stays.
        git(&here.repo, &["update-ref", SAVED, &sent]);
        here.write("edited", "something else\n");
        assert_eq!(here.restore().other(), Some(SAVED));
        assert_eq!(here.read("edited"), "something else\n");
    }

    #[test]
    fn an_item_without_any_work_has_none() {
        let mut here = Here::new();
        git(&here.worktree, &["reset", "-q", "--hard", "main"]);
        assert_eq!(here.find(), None);
        here.write("new", "new\n");
        let found = here.find().expect("only changes");
        assert_eq!(
            found.message("S-1").to_string(),
            "S-1 goes on with the uncommitted changes on scrum/demo/s-1"
        );
        here.item.key = "S-2".to_string();
        assert_eq!(here.find(), None, "there is no such branch");
    }

    #[test]
    fn what_goes_to_another_machine_is_what_was_found() {
        let here = Here::new();
        let first = git(&here.repo, &["rev-parse", "main"]);
        commit(&here.repo, "main goes on");
        let base = Base {
            branch: "main".to_string(),
            commit: git(&here.repo, &["rev-parse", "main"]),
        };
        let work = here.find().expect("some work");
        assert_eq!(work.base(&here.repo, base).expect("base").commit, first);
        let (sent, reference) = work.hand_over(&here.repo, "S-1", "mac").expect("send");
        assert_eq!((&sent.commit, &sent.changes), (&here.tip(), &None));
        assert_eq!(git(&here.repo, &["rev-parse", &reference]), here.tip());

        // Somebody commits it in between.
        here.write("edited", "changed\n");
        let work = here.find().expect("some work");
        commit(&here.worktree, "two");
        here.write("new", "new\n");
        let refused = work.hand_over(&here.repo, "S-1", "mac");
        let refused = refused.expect_err("refused").to_string();
        assert!(refused.contains("has just committed"), "{refused}");

        forget(&here.repo, "S-1");
        assert_eq!(rev_parse(&here.repo, &reference), None);
    }

    /// Whatever only this computer has is in the one reference that the history names.
    #[test]
    fn work_from_the_main_machine_takes_the_place_of_what_is_here_and_nothing_is_lost() {
        let mut here = Here::new();
        let sent = here.tip();
        let changes = here.save("from mac\n");

        // Both commits and changes that nobody else has.
        let own = commit(&here.worktree, "two");
        change_everything(&here);
        let taken = here.take_over(&sent, Some(&changes));
        assert_eq!(here.tip(), sent);
        assert_eq!(here.uncommitted(), " M edited");
        assert_eq!(here.read("edited"), "from mac\n");
        assert_eq!(here.read("ignored.log"), "a secret\n");
        let kept = taken.other().expect("kept").to_string();
        assert!(kept.starts_with("refs/scrum/kept/s-1-"), "{kept}");
        let show = |name: &str| git(&here.repo, &["show", &format!("{kept}:{name}")]);
        assert_eq!(
            (show("edited"), show("new")),
            ("and edited again".into(), "new".into())
        );
        assert_eq!(git(&here.repo, &["rev-parse", &format!("{kept}^")]), own);
        let note = format!("what was only on this computer is kept at {kept}");
        assert_eq!(here.kept(), std::slice::from_ref(&note));

        // The same once more finds everything in its place.
        let taken = here.take_over(&sent, Some(&changes));
        assert_eq!(taken.other(), None);
        assert_eq!(here.read("edited"), "from mac\n");
        assert_eq!(here.kept(), [note]);

        // Only commits, and only changes that are not in the way of anything.
        here.throw_away();
        let three = commit(&here.worktree, "three");
        let taken = here.take_over(&sent, None);
        let kept = taken.other().expect("kept").to_string();
        assert_eq!(git(&here.repo, &["rev-parse", &kept]), three);
        assert_eq!(
            (here.tip(), here.uncommitted()),
            (sent.clone(), String::new())
        );
        here.write("another", "new\n");
        let taken = here.take_over(&three, None);
        assert_eq!((here.tip(), here.uncommitted()), (three, String::new()));
        assert!(taken.other().is_some());
        assert_eq!(here.kept().len(), 3);
    }

    #[test]
    fn a_branch_without_a_worktree_is_kept_as_well() {
        let mut here = Here::new();
        let sent = here.tip();
        let own = commit(&here.worktree, "two");
        git(&here.repo, &["worktree", "remove", path(&here.worktree)]);
        let taken = here.take_over(&sent, None);
        assert_eq!(here.tip(), sent);
        let kept = taken.other().expect("kept");
        assert_eq!(git(&here.repo, &["rev-parse", kept]), own);

        git(&here.repo, &["branch", "-q", "-D", BRANCH]);
        let taken = here.take_over(&sent, None);
        assert_eq!((here.tip(), taken.other()), (sent, None));
    }

    /// Where Git ignores a file, nobody would notice that it has changed.
    #[test]
    fn an_ignored_file_in_the_way_is_not_overwritten() {
        let mut here = Here::new();
        let tip = here.tip();
        git(&here.repo, &["checkout", "-q", "-b", "other", BRANCH]);
        fs::write(here.repo.join("ignored.log"), "from mac\n").expect("write");
        git(&here.repo, &["add", "--force", "ignored.log"]);
        let sent = commit(&here.repo, "with a log");
        change_everything(&here);
        let continues = Continue {
            from: "air".to_string(),
            commit: sent,
            changes: None,
        };
        let (store, board, item) = (&mut here.store, &here.board, &here.item);
        let refused = EarlierWork::take_over(store, board, item, &here.repo, &continues, "main");
        let refused = format!("{:#}", refused.expect_err("refused"));
        assert!(refused.contains("ignored.log"), "{refused}");
        assert_eq!(here.read("ignored.log"), "a secret\n");
        assert_eq!(here.read("edited"), "and edited again\n");
        assert_eq!(here.tip(), tip);
    }

    #[test]
    fn the_brief_says_what_is_there_in_both_languages() {
        let mut here = Here::new();
        let both = |here: &Here| {
            let work = here.find().expect("some work");
            let brief = |language| work.brief_section("hub/main", &language);
            [brief(AgentLanguage::English), brief(AgentLanguage::Chinese)]
        };
        let [english, chinese] = both(&here);
        for part in [
            "on this computer.",
            "on the branch that is checked out here. ",
            "`git log hub/main..HEAD`",
            "`git diff HEAD`",
            "instead of starting over",
        ] {
            assert!(english.contains(part), "{part}: {english}");
        }
        for part in [
            "在这台电脑上",
            "提交在当前检出的分支上。",
            "`git log hub/main..HEAD`",
            "`git diff HEAD`",
            "不要从头来",
        ] {
            assert!(chinese.contains(part), "{part}: {chinese}");
        }

        here.write("edited", "changed\n");
        let note = Message::new(
            event_note::STARTED_ON,
            ["scrum-demo-s-1", "mini"].map(Into::into),
        );
        let started = here.store.record_item_event(
            here.board.id,
            "S-1",
            EventKind::Started,
            Some(&note.to_string()),
        );
        started.expect("record");
        let [english, chinese] = both(&here);
        assert!(english.contains("on the machine `mini`."), "{english}");
        assert!(english.contains("still uncommitted"), "{english}");
        assert!(chinese.contains("在机器 `mini` 上"), "{chinese}");
        assert!(chinese.contains("仍然没有提交"), "{chinese}");
    }

    /// A branch or reference with shell characters still reaches Git as one word.
    #[test]
    fn the_brief_quotes_branches_and_references_with_shell_characters() {
        for (base, other) in [("fix\"x", "a$b"), ("a$b", "a;b"), ("a;b", "fix\"x")] {
            let (_dir, repo) = branches(&[base, other]);
            for language in [AgentLanguage::English, AgentLanguage::Chinese] {
                let mut work = EarlierWork::for_brief(None);
                work.other = Some(other.to_string());
                let text = work.brief_section(base, &language);
                let commands: Vec<&str> = text
                    .split('`')
                    .skip(1)
                    .step_by(2)
                    .filter(|part| {
                        part.starts_with("git log ") || part.starts_with("git diff HEAD ")
                    })
                    .collect();
                assert_eq!(commands.len(), 3, "{text}");
                for command in commands {
                    shell(&repo, command);
                }
            }
        }
        let mut ordinary = EarlierWork::for_brief(None);
        ordinary.other = Some("refs/scrum/saved/s-1".to_string());
        for language in [AgentLanguage::English, AgentLanguage::Chinese] {
            let text = ordinary.brief_section("main", &language);
            for command in [
                "`git log main..HEAD`",
                "`git log main..refs/scrum/saved/s-1`",
                "`git diff HEAD refs/scrum/saved/s-1`",
            ] {
                assert!(text.contains(command), "{command}: {text}");
            }
        }
    }
}
