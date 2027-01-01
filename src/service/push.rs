//! Pushing what is merged into the Base Branch: what a push would bring to the remote, and the push of
//! exactly that, once the human has confirmed it (ADR 0007).

use std::env;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::anyhow;
use serde::{Deserialize, Serialize};

use super::bundle::git;
use super::finalize::{checkout_on, rev_parse, shell_word};
use super::follow::count;
use super::refusal::Refusal;
use super::remote::{Failure, Remote, own_name};
use super::unpushed::{Commits, Unpushed};
use super::worktree::configured_or_current_branch;
use crate::config::Config;
use crate::domain::{Board, short_commit};
use crate::store::{Store, StoreError};

/// What to do if Git or `ssh` would have asked for a password.
pub const PASSWORD: &str = "If a password is missing: a key of `ssh` needs `ssh-add` first. For any other \
                        address, have a credential helper keep it, or run \
                        `GIT_TERMINAL_PROMPT=1 herdr-scrum push` in a terminal to have Git ask for it";

/// Why there was no push. Nothing is forced and nothing is merged to make one possible.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Serialize, Deserialize)]
pub enum NotPushed {
    #[error(
        "nothing was pushed: the settings of Git do not say where {branch} is pushed to; this sets \
         it:\n  {command}"
    )]
    NoRemote { branch: String, command: String },

    /// The remote did not say where the branch is, or did not send it.
    #[error(
        "nothing was pushed: {remote} cannot be asked where {branch} is. Git says:\n{said}\n\n{PASSWORD}"
    )]
    NoAnswer {
        branch: String,
        remote: String,
        said: String,
    },

    #[error(
        "nothing was pushed: {remote} did not answer within {}. See whether it can be reached, for \
         example with `{command}`, then push again\n\n{PASSWORD}",
        seconds(*.limit)
    )]
    NoAnswerInTime {
        remote: String,
        limit: Duration,
        command: String,
    },

    #[error(
        "nothing was pushed: {there} on {remote} has {}, and a push never takes commits away. \
         Merge them into {branch} first, then push again:\n  {command}",
        lacking(*.commits, .branch)
    )]
    Behind {
        branch: String,
        remote: String,
        /// The branch there.
        there: String,
        /// How many the Base Branch does not have.
        commits: usize,
        command: String,
    },

    #[error("nothing was pushed: {branch} on {remote} is being changed at the moment; push again")]
    Moving { branch: String, remote: String },

    /// The human has confirmed another place than the settings name by now.
    #[error(
        "nothing was pushed: the settings of Git do not push {branch} to {place} any more; look at \
         it again, then push"
    )]
    AnotherPlace { branch: String, place: String },

    /// Another window of the board was faster.
    #[error("nothing was pushed: another push of this board to {place} is under way")]
    UnderWay { place: String },

    /// The process that pushed was killed, or never ran.
    #[error(
        "the push to {place} was ended before it was done; `herdr-scrum push --dry-run` shows \
         whether anything has arrived"
    )]
    Interrupted { place: String },

    /// What Git or the hook has written about it went to whoever called [`push`].
    #[error(
        "nothing was pushed to {branch} on {remote}: what Git wrote says why ({how}){}",
        password_advice(*.needs_password)
    )]
    Refused {
        branch: String,
        remote: String,
        how: String,
        /// Git could not log in. `false` if that is not certain, so that no advice is added.
        #[serde(default)]
        needs_password: bool,
    },

    #[error(
        "the push to {branch} on {remote} took longer than {} and was ended; the time of a \
         `pre-push` hook counts as well. `herdr-scrum push --dry-run` shows whether anything has \
         arrived",
        seconds(*.limit)
    )]
    TookTooLong {
        branch: String,
        remote: String,
        limit: Duration,
    },
}

fn seconds(limit: Duration) -> String {
    match limit.as_secs() {
        0 => format!("{} ms", limit.as_millis()),
        seconds if seconds % 60 == 0 => format!("{} min", seconds / 60),
        seconds => format!("{seconds} s"),
    }
}

fn lacking(commits: usize, branch: &str) -> String {
    match commits {
        1 => format!("1 commit that {branch} lacks"),
        _ => format!("{commits} commits that {branch} lacks"),
    }
}

fn password_advice(needed: bool) -> String {
    match needed {
        true => format!("\n\n{PASSWORD}"),
        false => String::new(),
    }
}

/// What a push does, for the human to confirm. [`push`] does this and nothing else.
#[derive(Debug, Clone, Serialize)]
pub struct PushPlan {
    /// The Base Branch of the board.
    pub branch: String,
    /// The commit that the remote gets, with all that it builds on.
    pub commit: String,
    /// The name of the remote, or its address if the settings have no name for it.
    pub remote: String,
    /// Where that is, without a user and a password.
    pub addresses: Vec<String>,
    /// When there are several push addresses, the first one, which was asked where the branch is,
    /// without a user and a password. Git pushes to all of them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compared_with: Option<String>,
    pub remote_branch: String,
    /// Where the branch is there. `None` if the push creates it.
    pub remote_commit: Option<String>,
    #[serde(flatten)]
    pub unpushed: Unpushed,
    #[serde(skip)]
    repo: PathBuf,
    #[serde(skip)]
    target: Remote,
}

/// What has become of a push that the remote has accepted.
#[derive(Debug)]
pub struct Pushed {
    /// What was merged after the plan was made.
    pub left: Unpushed,
    /// What went wrong afterwards, which does not change that the commits are there.
    pub warnings: Vec<String>,
}

/// Ask the remote where its branch is, and find out what it lacks. This changes nothing there. Git
/// and `ssh` can ask the user in the terminal of this process, if they have set that.
pub fn plan_push(store: &Store, config: &Config, board: &Board) -> anyhow::Result<PushPlan> {
    Ok(ask(config, board, |remote| remote)?.plan(store, board)?)
}

/// What the remote has answered, and the commits that it lacks. [`Self::plan`] finds the items in
/// them: only that needs the database.
#[derive(Debug)]
pub struct Asked {
    repo: PathBuf,
    branch: String,
    commit: String,
    target: Remote,
    there: Option<String>,
    commits: Commits,
}

/// The first part of [`plan_push`], for a thread of the board on the screen: it can take a while,
/// and nobody can be asked anything.
pub fn ask_remote(config: &Config, board: &Board) -> anyhow::Result<Asked> {
    ask(config, board, Remote::without_terminal)
}

fn ask(
    config: &Config,
    board: &Board,
    run_as: impl FnOnce(Remote) -> Remote,
) -> anyhow::Result<Asked> {
    let repo = repository(board)?;
    let branch =
        configured_or_current_branch(&repo, config.base_branch_for(&board.slug).as_deref())?;
    let tip = || {
        rev_parse(&repo, &format!("refs/heads/{branch}")).ok_or_else(|| {
            let (base, repo) = (branch.clone(), repo.display().to_string());
            Refusal::BaseBranchMissing { base, repo }
        })
    };
    tip()?;
    let Some(target) = Remote::of(&repo, &branch)?.map(run_as) else {
        let command = how_to_set(&repo, &branch)?;
        return Err(NotPushed::NoRemote { branch, command }.into());
    };

    let no_answer = |failure| no_answer(&repo, &target, failure);
    let there = target.commit().map_err(no_answer)?;
    if let Some(there) = &there {
        if rev_parse(&repo, there).is_none() {
            target.fetch().map_err(no_answer)?;
            if rev_parse(&repo, there).is_none() {
                let (branch, remote) = (target.branch().to_string(), target.name());
                return Err(NotPushed::Moving { branch, remote }.into());
            }
        }
    }
    // The board counts from there what is not pushed yet, see `service::unpushed`. A question that
    // found no branch there says that everything merged is unpushed. At worst it goes on with what
    // Git knew before.
    let _ = target.note(there.as_deref());
    let commit = tip()?;
    if let Some(there) = &there {
        let commits = count(&repo, &[there, &format!("^{commit}")])?;
        if commits > 0 {
            return Err(NotPushed::Behind {
                command: how_to_merge(&repo, &branch, &target)?,
                branch,
                remote: target.name(),
                there: target.branch().to_string(),
                commits,
            }
            .into());
        }
    }
    Ok(Asked {
        commits: Commits::between(&repo, &branch, &commit, there.as_deref())?,
        repo,
        branch,
        commit,
        target,
        there,
    })
}

fn repository(board: &Board) -> Result<PathBuf, Refusal> {
    let no_repository = || Refusal::NoRepository {
        board: board.slug.clone(),
    };
    let repo = board.repo_root.clone().ok_or_else(no_repository)?;
    match Path::new(&repo).is_dir() {
        true => Ok(repo.into()),
        false => Err(Refusal::RepositoryGone { repo }),
    }
}

impl Asked {
    pub fn plan(self, store: &Store, board: &Board) -> Result<PushPlan, StoreError> {
        let addresses = self.target.addresses().to_vec();
        let compared_with = (addresses.len() > 1).then(|| addresses[0].clone());
        Ok(PushPlan {
            unpushed: self.commits.with_items(store, board)?,
            branch: self.branch,
            commit: self.commit,
            remote: self.target.name(),
            addresses,
            compared_with,
            remote_branch: self.target.branch().to_string(),
            remote_commit: self.there,
            repo: self.repo,
            target: self.target,
        })
    }
}

/// What the human has confirmed, for another process that does it: that gets a [`PushPlan`] from
/// this again, without asking the remote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Confirmed {
    branch: String,
    commit: String,
    remote: String,
    addresses: Vec<String>,
    remote_branch: String,
    remote_commit: Option<String>,
    /// How many commits that are.
    pub commits: usize,
}

impl Confirmed {
    pub fn of(plan: &PushPlan) -> Self {
        Self {
            branch: plan.branch.clone(),
            commit: plan.commit.clone(),
            remote: plan.remote.clone(),
            addresses: plan.addresses.clone(),
            remote_branch: plan.remote_branch.clone(),
            remote_commit: plan.remote_commit.clone(),
            commits: plan.unpushed.commits,
        }
    }

    /// The branch on the remote, as Git writes it: `origin/main`.
    pub fn place(&self) -> String {
        format!("{}/{}", self.remote, self.remote_branch)
    }

    /// The plan that was confirmed, for a process without a terminal. Refused if the settings of Git
    /// lead to another place by now.
    pub(super) fn plan(&self, store: &Store, board: &Board) -> anyhow::Result<PushPlan> {
        let repo = repository(board)?;
        let target = Remote::of(&repo, &self.branch)?.filter(|target| {
            target.name() == self.remote
                && target.branch() == self.remote_branch
                && target.addresses() == self.addresses
        });
        let another_place = || NotPushed::AnotherPlace {
            branch: self.branch.clone(),
            place: self.place(),
        };
        let asked = Asked {
            target: target.ok_or_else(another_place)?.without_terminal(),
            commits: Commits::between(
                &repo,
                &self.branch,
                &self.commit,
                self.remote_commit.as_deref(),
            )?,
            repo,
            branch: self.branch.clone(),
            commit: self.commit.clone(),
            there: self.remote_commit.clone(),
        };
        Ok(asked.plan(store, board)?)
    }
}

/// Push the commit of the `plan`, which the human has confirmed, and nothing that was merged since.
/// `live` gets what Git and the `pre-push` hook of the user write. `caller_pane` is where this was
/// asked for: the history says so if an agent of the board works there.
pub fn push(
    store: &mut Store,
    board: &Board,
    plan: &PushPlan,
    caller_pane: Option<&str>,
    live: &mut dyn FnMut(&str),
) -> anyhow::Result<Pushed> {
    let (branch, remote) = (plan.remote_branch.clone(), plan.remote.clone());
    let pushed = plan.target.push(&plan.commit, live);
    pushed.map_err(|failure| match failure {
        Failure::Git(how) => NotPushed::Refused {
            branch,
            remote,
            how,
            needs_password: false,
        },
        Failure::Refused {
            how,
            needs_password,
        } => NotPushed::Refused {
            branch,
            remote,
            how,
            needs_password,
        },
        Failure::TimeIsUp(limit) => NotPushed::TookTooLong {
            branch,
            remote,
            limit,
        },
    })?;

    // Where the branch is there is known now, for the count on the board.
    let _ = plan.target.note(Some(&plan.commit));
    let mut warnings = Vec::new();
    let who = own_name(&plan.repo).or_else(|| env::var("USER").ok());
    let who = who.as_deref().unwrap_or("somebody");
    let items: Vec<i64> = plan.unpushed.items.iter().map(|item| item.id).collect();
    let commit = short_commit(&plan.commit);
    if let Err(error) = store.record_push(&items, who, &plan.place(), commit, caller_pane) {
        warnings.push(format!("the history of the items lacks the push: {error}"));
    }
    let left = rev_parse(&plan.repo, &format!("refs/heads/{}", plan.branch))
        .ok_or_else(|| anyhow!("there is no branch {} any more", plan.branch))
        .and_then(|tip| {
            let pushed = Some(plan.commit.as_str());
            let left = Commits::between(&plan.repo, &plan.branch, &tip, pushed)?;
            Ok(left.with_items(store, board)?)
        });
    let left = left.unwrap_or_else(|error| {
        warnings.push(format!(
            "cannot tell whether anything was merged meanwhile: {error:#}"
        ));
        Unpushed::default()
    });
    Ok(Pushed { left, warnings })
}

impl PushPlan {
    /// The branch on the remote, as Git writes it: `origin/main`.
    pub fn place(&self) -> String {
        format!("{}/{}", self.remote, self.remote_branch)
    }
}

fn no_answer(repo: &Path, target: &Remote, failure: Failure) -> NotPushed {
    let (branch, remote) = (target.branch().to_string(), target.name());
    match failure {
        Failure::Git(said) | Failure::Refused { how: said, .. } => NotPushed::NoAnswer {
            branch,
            said,
            remote,
        },
        Failure::TimeIsUp(limit) => NotPushed::NoAnswerInTime {
            command: git_command(repo, &["ls-remote", &target.command_address(), &branch]),
            remote,
            limit,
        },
    }
}

/// The command that says where `branch` is pushed to, and one that adds a remote if there is none.
fn how_to_set(repo: &Path, branch: &str) -> anyhow::Result<String> {
    let remotes = git(repo, &["remote"])?;
    let remotes = String::from_utf8_lossy(&remotes);
    let remotes: Vec<&str> = remotes.lines().collect();
    let remote = match remotes.as_slice() {
        [] => "origin",
        all => all
            .iter()
            .find(|name| **name == "origin")
            .unwrap_or(&all[0]),
    };
    // It can only be the upstream if it was fetched once.
    let upstream = format!("{remote}/{branch}");
    let set = if rev_parse(repo, &format!("refs/remotes/{upstream}")).is_some() {
        let option = format!("--set-upstream-to={upstream}");
        git_command(repo, &["branch", &option, branch])
    } else {
        let key = format!("branch.{branch}.pushRemote");
        git_command(repo, &["config", &key, remote])
    };
    Ok(if remotes.is_empty() {
        let add = git_command(repo, &["remote", "add", remote, "ADDRESS"]);
        format!("{add} && {set}")
    } else {
        set
    })
}

/// The command that merges what only the remote has, where the Base Branch is checked out.
fn how_to_merge(repo: &Path, branch: &str, target: &Remote) -> anyhow::Result<String> {
    let (remote, there) = (target.command_address(), target.branch());
    let pull = ["pull", "--no-rebase", &remote, there];
    Ok(match checkout_on(repo, branch)? {
        Some(checkout) => git_command(&checkout, &pull),
        // A pull goes to whatever is checked out.
        None => {
            let switch = git_command(repo, &["switch", branch]);
            format!("{switch} && {}", git_command(repo, &pull))
        }
    })
}

fn git_command(repo: &Path, args: &[&str]) -> String {
    let repo = repo.to_string_lossy();
    let words = ["git", "-C", &repo].into_iter().chain(args.iter().copied());
    words.map(shell_word).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
impl PushPlan {
    /// A push that nobody carries out. The names are in Chinese for the tests of the board, which
    /// look for fixed text in English.
    pub fn sample(address: &str, unpushed: Unpushed) -> Self {
        let target = Remote::sample(address);
        Self {
            branch: "main".to_string(),
            commit: "1234567".repeat(6),
            remote: "远程".to_string(),
            addresses: target.addresses().to_vec(),
            compared_with: None,
            remote_branch: "主干".to_string(),
            remote_commit: Some("7654321".repeat(6)),
            unpushed,
            repo: "/nonexistent".into(),
            target,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    use std::process::Command;

    use crate::domain::{EventKind, Status};
    use crate::process;
    use crate::service::bundle::tests::{commit, git, identify, path};
    use crate::service::moves::tests::new_item;
    use crate::test_fake::write_fake;

    /// A board on a repository whose `main` is at `origin` with its only commit, a bare
    /// repository next to it.
    pub(crate) struct Desk {
        pub dir: tempfile::TempDir,
        pub store: Store,
        pub board: Board,
        pub config: Config,
    }

    impl Desk {
        /// `items` are the titles of S-1 and so on.
        pub fn new(items: &[&str]) -> Self {
            let desk = Self::without_remote(items);
            let (repo, origin) = (desk.repo(), desk.origin());
            git(
                desk.dir.path(),
                &["init", "-q", "--bare", "-b", "main", path(&origin)],
            );
            git(&repo, &["remote", "add", "origin", path(&origin)]);
            git(&repo, &["push", "-q", "-u", "origin", "main"]);
            desk
        }

        pub fn without_remote(items: &[&str]) -> Self {
            let dir = tempfile::tempdir().expect("tempdir");
            // As Git names it.
            let repo = dir.path().canonicalize().expect("real path").join("repo");
            git(dir.path(), &["init", "-q", "-b", "main", path(&repo)]);
            identify(&repo);
            commit(&repo, "first");
            let mut store = Store::open(&dir.path().join("scrum.db")).expect("store");
            let board = store.get_or_create_board("demo", "Demo", Some(&repo));
            let board = board.expect("board");
            for title in items {
                let created = store.create_item(board.id, &new_item(title), None);
                created.expect("item");
            }
            Self {
                dir,
                store,
                board,
                config: Config::default(),
            }
        }

        pub fn repo(&self) -> PathBuf {
            PathBuf::from(self.board.repo_root.as_deref().expect("a repository"))
        }

        pub fn origin(&self) -> PathBuf {
            self.dir.path().join("origin.git")
        }

        /// Merge a branch of the item with one commit, as a human does it by hand.
        pub fn merge(&self, key: &str, option: &str) -> String {
            let (repo, branch) = (self.repo(), format!("scrum/demo/{}", key.to_lowercase()));
            git(&repo, &["switch", "-q", "-c", &branch]);
            commit(&repo, &format!("work on {key}"));
            git(&repo, &["switch", "-q", "main"]);
            git(&repo, &["merge", "-q", option, &branch]);
            self.at("main")
        }

        pub fn at(&self, name: &str) -> String {
            git(&self.repo(), &["rev-parse", name])
        }

        pub fn at_origin(&self) -> String {
            git(&self.origin(), &["rev-parse", "main"])
        }

        /// A bare repository next to the board's, with `main` at `at`.
        pub fn pushed(&self, name: &str, at: &str) -> PathBuf {
            let pushed = self.dir.path().join(name);
            git(
                self.dir.path(),
                &["init", "-q", "--bare", "-b", "main", path(&pushed)],
            );
            let tip = format!("{at}:refs/heads/main");
            git(&self.repo(), &["push", "-q", path(&pushed), &tip]);
            pushed
        }

        /// Set a setting of Git in the repository of the board.
        pub fn set(&self, name: &str, value: &str) {
            git(&self.repo(), &["config", name, value]);
        }

        /// Run Git in `dir` and return its first line.
        pub fn git_in(&self, dir: &Path, args: &[&str]) -> String {
            git(dir, args)
        }

        /// Somebody else pushes a commit.
        pub fn push_from_elsewhere(&self) -> String {
            let other = self.dir.path().join("other");
            let origin = self.origin();
            let clone = ["clone", "-q", path(&origin), path(&other)];
            git(self.dir.path(), &clone);
            identify(&other);
            let theirs = commit(&other, "theirs");
            git(&other, &["push", "-q", "origin", "main"]);
            theirs
        }

        pub fn plan(&self) -> anyhow::Result<PushPlan> {
            plan_push(&self.store, &self.config, &self.board)
        }

        pub fn why_not(&self) -> NotPushed {
            let refused = self.plan().expect_err("no plan");
            refused.downcast().expect("a reason")
        }

        pub fn push(&mut self, plan: &PushPlan) -> anyhow::Result<Pushed> {
            push(&mut self.store, &self.board, plan, None, &mut |_| {})
        }

        /// The notes about pushes in the history of an item.
        pub fn history(&self, key: &str) -> Vec<String> {
            let item = self.store.get_item(self.board.id, key).expect("read");
            let events = self.store.events_for_item(item.expect("item").id);
            let events = events.expect("events").into_iter();
            let pushes = events.filter(|event| event.is(EventKind::Pushed));
            pushes.filter_map(|event| event.note).collect()
        }
    }

    pub(crate) fn keys(unpushed: &Unpushed) -> Vec<&str> {
        unpushed.items.iter().map(|it| it.key.as_str()).collect()
    }

    #[test]
    fn what_was_shown_is_pushed_and_not_what_is_merged_meanwhile() {
        let mut desk = Desk::new(&["one", "two", "three", "four"]);
        let before = desk.at_origin();
        desk.merge("S-1", "--no-ff");
        let shown = desk.merge("S-2", "--ff-only");
        for status in [
            Status::Ready,
            Status::InProgress,
            Status::Review,
            Status::Done,
        ] {
            let moved = desk.store.move_item(desk.board.id, "S-2", status);
            moved.expect("move");
        }
        // Somebody has just begun with this one.
        git(&desk.repo(), &["branch", "scrum/demo/s-3"]);

        let plan = desk.plan().expect("a plan");
        assert_eq!(plan.commit, shown);
        assert_eq!(plan.remote_commit, Some(before));
        assert_eq!(plan.place(), "origin/main");
        assert_eq!(plan.unpushed.commits, 3, "two of work and a merge");
        assert_eq!(keys(&plan.unpushed), ["S-1", "S-2"]);

        let later = desk.merge("S-4", "--no-ff");
        let pushed = desk.push(&plan).expect("a push");
        assert_eq!(desk.at_origin(), shown);
        assert_eq!(desk.at("origin/main"), shown);
        assert_eq!(pushed.left.commits, 2);
        assert_eq!(keys(&pushed.left), ["S-4"]);
        assert_eq!(pushed.warnings, [""; 0]);
        let note = format!("Test pushed it to origin/main at {}", &shown[..7]);
        assert_eq!(desk.history("S-1"), [note.as_str()]);
        assert_eq!(desk.history("S-2"), [note]);
        assert_eq!(desk.history("S-3"), [""; 0]);
        assert_eq!(desk.history("S-4"), [""; 0]);

        let plan = desk.plan().expect("a plan");
        assert_eq!(keys(&plan.unpushed), ["S-4"]);
        desk.push(&plan).expect("a push");
        assert_eq!(desk.at_origin(), later);
        assert_eq!(desk.plan().expect("a plan").unpushed, Unpushed::default());
    }

    /// Somebody has asked for it, but it was not the human who ran the command.
    #[test]
    fn the_history_says_that_an_agent_of_the_board_has_pushed() {
        let mut desk = Desk::new(&["one"]);
        let pane = Some("w5:p1");
        let (store, id) = (&mut desk.store, desk.board.id);
        let linked = store.link_item(id, "S-1", None, pane, None, Some("dev"));
        linked.expect("link");
        for (caller, who) in [(pane, "an agent of Test"), (Some("w5:p2"), "Test")] {
            commit(&desk.repo(), who);
            let (repo, branch) = (desk.repo(), "scrum/demo/s-1");
            git(&repo, &["branch", "-f", branch]);
            git(&repo, &["switch", "-q", branch]);
            commit(&repo, &format!("work of {who}"));
            git(&repo, &["switch", "-q", "main"]);
            git(&repo, &["merge", "-q", "--no-ff", branch]);
            let plan = desk.plan().expect("a plan");
            let (store, board) = (&mut desk.store, &desk.board);
            push(store, board, &plan, caller, &mut |_| {}).expect("a push");
            let note = format!("{who} pushed it to origin/main at {}", &plan.commit[..7]);
            assert_eq!(desk.history("S-1").last(), Some(&note));
            let by_human = desk.store.events_by_human(id).expect("events");
            let item = desk.store.get_item(id, "S-1").expect("read").expect("item");
            let last = desk.store.events_for_item(item.id).expect("events").pop();
            let is_own = by_human.contains(&last.expect("an event").id);
            assert_eq!(is_own, caller != pane, "{who}");
        }
    }

    /// The settings can have a fetch put the branch anywhere, and Git protects what is there. Who
    /// only looks at what a push would do has not asked for any of that to change.
    #[test]
    fn a_question_moves_nothing_but_what_git_knows_of_its_remotes() {
        let desk = Desk::new(&[]);
        let repo = desk.repo();
        git(&repo, &["tag", "stable"]);
        git(&repo, &["update-ref", "refs/mine/stable", "main"]);
        let pushed = commit(&repo, "pushed by hand");
        git(&repo, &["push", "-q", path(&desk.origin()), "main"]);
        commit(&repo, "ours");
        let set = |refspecs: &[&str]| {
            git(&repo, &["config", "--unset-all", "remote.origin.fetch"]);
            for refspec in refspecs {
                git(&repo, &["config", "--add", "remote.origin.fetch", refspec]);
            }
        };
        let others = || {
            let all = git(&repo, &["for-each-ref"]);
            let others = all.lines().filter(|line| !line.contains("refs/remotes/"));
            others.map(str::to_string).collect::<Vec<_>>()
        };
        let before = others();
        assert_eq!(before.len(), 3, "{before:?}");

        // The commit that the remote has is here.
        let refspecs = [
            "refs/heads/main:refs/tags/stable",
            "+refs/heads/main:refs/tags/stable",
            "+refs/heads/main:refs/mine/stable",
            "+refs/*:refs/*",
        ];
        for refspec in refspecs {
            set(&[refspec]);
            let plan = desk.plan().expect("a plan");
            assert_eq!(plan.remote_commit.as_ref(), Some(&pushed));
            assert_eq!(others(), before, "{refspec}");
        }

        // Now it has to be fetched. The board asks in the same way.
        let theirs = desk.push_from_elsewhere();
        assert!(rev_parse(&repo, &theirs).is_none());
        set(&[&refspecs[..], &["+refs/heads/*:refs/remotes/origin/*"]].concat());
        ask_remote(&desk.config, &desk.board).expect_err("it is behind");
        assert!(rev_parse(&repo, &theirs).is_some());
        assert_eq!(others(), before);
        assert_eq!(desk.at("refs/remotes/origin/main"), theirs);
    }

    /// As with a fetch, only a `+` lets commits go that the remote does not have any more.
    #[test]
    fn a_question_takes_commits_from_a_remote_branch_only_if_the_settings_say_so() {
        for (refspec, moves) in [
            ("refs/heads/*:refs/remotes/origin/*", false),
            ("+refs/heads/*:refs/remotes/origin/*", true),
        ] {
            let desk = Desk::new(&[]);
            let (repo, there) = (desk.repo(), "refs/remotes/origin/main");
            let at_origin = desk.at_origin();
            commit(&repo, "ours");
            git(&repo, &["config", "remote.origin.fetch", refspec]);
            git(&repo, &["update-ref", there, "main"]);
            let plan = desk.plan().expect("a plan");
            assert_eq!(plan.remote_commit.as_ref(), Some(&at_origin));
            let expected = if moves { at_origin } else { desk.at("main") };
            assert_eq!(desk.at(there), expected, "{refspec}");

            // It goes forward in any case, and is there again if it was not.
            git(&repo, &["push", "-q", path(&desk.origin()), "main"]);
            for reset in [
                &["update-ref", there, "main~1"][..],
                &["update-ref", "-d", there],
            ] {
                git(&repo, reset);
                desk.plan().expect("a plan");
                assert_eq!(desk.at(there), desk.at("main"), "{refspec} {reset:?}");
            }
        }
    }

    #[test]
    fn commits_that_only_the_remote_has_are_never_taken_away() {
        let mut desk = Desk::new(&[]);
        let plan = {
            commit(&desk.repo(), "ours");
            desk.plan().expect("a plan")
        };
        // Whatever the settings say about other pushes.
        let repo = desk.repo();
        for (name, value) in [
            ("remote.origin.push", "+refs/heads/main:refs/heads/main"),
            ("push.default", "matching"),
            ("push.followTags", "true"),
        ] {
            git(&repo, &["config", name, value]);
        }
        let theirs = desk.push_from_elsewhere();

        // After the human has looked at it: Git refuses.
        let mut heard = String::new();
        let refused = push(&mut desk.store, &desk.board, &plan, None, &mut |text| {
            heard.push_str(text);
        });
        let refused = refused.expect_err("it is behind").downcast();
        let refused: NotPushed = refused.expect("a reason");
        assert!(matches!(refused, NotPushed::Refused { .. }), "{refused:?}");
        assert!(heard.contains("[rejected]"), "{heard}");
        assert_eq!(desk.at_origin(), theirs);

        // And before that: nobody is asked.
        let NotPushed::Behind {
            commits, command, ..
        } = desk.why_not()
        else {
            panic!("{:?}", desk.why_not());
        };
        assert_eq!(commits, 1);
        assert_eq!(desk.at_origin(), theirs);
        desk.config = toml::from_str("[worktree]\nbase_branch = \"main\"").expect("config");
        git(&repo, &["switch", "-q", "-c", "elsewhere"]);
        let NotPushed::Behind { command: other, .. } = desk.why_not() else {
            panic!("{:?}", desk.why_not());
        };
        assert_eq!(
            other,
            format!("git -C {} switch main && {command}", path(&repo))
        );

        // The command that it names is all that is missing.
        let run = process::output(Command::new("sh").args(["-c", &other]));
        assert!(run.expect("run it").status.success(), "{other}");
        let plan = desk.plan().expect("a plan");
        desk.push(&plan).expect("a push");
        assert_eq!(desk.at_origin(), desk.at("main"));

        // With this, `git push` forces all branches.
        git(&repo, &["config", "remote.origin.mirror", "true"]);
        let kept = commit(&repo, "more");
        let plan = desk.plan().expect("a plan");
        desk.push(&plan).expect_err("Git refuses a single branch");
        assert_ne!(desk.at_origin(), kept);
    }

    #[test]
    fn only_the_branch_is_pushed() {
        let mut desk = Desk::new(&[]);
        let repo = desk.repo();
        let shown = commit(&repo, "ours");
        git(&repo, &["tag", "-a", "v1", "-m", "v1"]);
        git(&repo, &["branch", "other"]);
        git(&repo, &["config", "push.followTags", "true"]);
        let plan = desk.plan().expect("a plan");
        desk.push(&plan).expect("a push");
        let there = git(
            &desk.origin(),
            &["for-each-ref", "--format=%(objectname) %(refname)"],
        );
        assert_eq!(there, format!("{shown} refs/heads/main"));
    }

    #[test]
    fn a_refusal_without_settings_names_the_command_that_sets_them() {
        let command_of = |desk: &Desk| match desk.why_not() {
            NotPushed::NoRemote { branch, command } => {
                assert_eq!(branch, "main");
                command
            }
            other => panic!("{other:?}"),
        };
        let run = |command: &str| {
            let run = process::output(Command::new("sh").args(["-c", command]));
            assert!(run.expect("run it").status.success(), "{command}");
        };

        let desk = Desk::without_remote(&[]);
        let origin = desk.origin();
        git(desk.dir.path(), &["init", "-q", "--bare", path(&origin)]);
        run(&command_of(&desk).replace("ADDRESS", path(&origin)));
        let plan = desk.plan().expect("a plan");
        assert_eq!(plan.remote_commit, None, "the push creates the branch");
        assert_eq!(plan.unpushed.commits, 1);

        let mut desk = Desk::new(&[]);
        git(&desk.repo(), &["branch", "--unset-upstream", "main"]);
        let command = command_of(&desk);
        assert!(command.ends_with("branch --set-upstream-to=origin/main main"));
        run(&command);
        commit(&desk.repo(), "second");
        let plan = desk.plan().expect("a plan");
        desk.push(&plan).expect("a push");
        assert_eq!(desk.at_origin(), desk.at("main"));
    }

    #[test]
    fn the_hook_of_the_user_runs_and_can_refuse() {
        let mut desk = Desk::new(&["one"]);
        let before = desk.at_origin();
        desk.merge("S-1", "--no-ff");
        let hook = desk.repo().join(".git/hooks/pre-push");
        let script = |code| format!("#!/bin/sh\necho tests of $1\necho failed >&2\nexit {code}\n");
        let plan = desk.plan().expect("a plan");
        for (code, arrives) in [(1, false), (0, true)] {
            write_fake(&hook, script(code));
            let mut heard = String::new();
            let result = push(&mut desk.store, &desk.board, &plan, None, &mut |text| {
                heard.push_str(text);
            });
            if !arrives {
                let error = result.as_ref().expect_err("the hook refuses");
                let why = error.downcast_ref::<NotPushed>().expect("a reason");
                let NotPushed::Refused { needs_password, .. } = why else {
                    panic!("{why:?}");
                };
                assert!(!needs_password, "{why:?}");
                assert!(!why.to_string().contains(PASSWORD), "{why}");
            }
            assert_eq!(result.is_ok(), arrives, "{result:?}");
            assert!(heard.starts_with("tests of origin\nfailed\n"), "{heard}");
            assert_eq!(desk.at_origin() != before, arrives);
            assert_eq!(desk.history("S-1").len(), usize::from(arrives));
        }
    }

    #[test]
    fn a_refusal_names_the_advice_about_a_password_only_when_it_could_not_log_in() {
        let refused = |needs_password| NotPushed::Refused {
            branch: "main".to_string(),
            remote: "origin".to_string(),
            how: "git ended with exit status: 1".to_string(),
            needs_password,
        };
        assert!(!refused(false).to_string().contains(PASSWORD));
        assert!(refused(true).to_string().contains(PASSWORD));
    }

    #[test]
    fn a_hook_of_the_remote_refuses_without_advice_about_passwords() {
        let mut desk = Desk::new(&[]);
        commit(&desk.repo(), "ours");
        let hook = desk.origin().join("hooks/pre-receive");
        std::fs::create_dir_all(hook.parent().expect("a directory")).expect("mkdir");
        write_fake(&hook, "#!/bin/sh\necho 'protected branch' >&2\nexit 1\n");
        let plan = desk.plan().expect("a plan");
        let mut heard = String::new();
        let refused = push(&mut desk.store, &desk.board, &plan, None, &mut |text| {
            heard.push_str(text);
        })
        .expect_err("refused");
        let why: NotPushed = refused.downcast().expect("a reason");
        let NotPushed::Refused { needs_password, .. } = &why else {
            panic!("{why:?}");
        };
        assert!(!*needs_password, "{why:?}");
        assert!(!why.to_string().contains(PASSWORD), "{why}");
        assert!(heard.contains("protected branch"), "{heard}");
        assert!(heard.contains("[remote rejected]"), "{heard}");
    }

    #[test]
    fn another_push_address_says_what_is_missing_there() {
        let mut desk = Desk::new(&["one"]);
        let repo = desk.repo();
        let before = desk.at_origin();
        let pushed = desk.dir.path().join("push.git");
        git(
            desk.dir.path(),
            &["init", "-q", "--bare", "-b", "main", path(&pushed)],
        );
        git(
            &repo,
            &[
                "push",
                "-q",
                path(&pushed),
                &format!("{before}:refs/heads/main"),
            ],
        );
        git(&repo, &["config", "remote.origin.pushurl", path(&pushed)]);
        // The fetch address gets everything; the push address lacks the work of the item.
        let merged = desk.merge("S-1", "--no-ff");
        git(&repo, &["push", "-q", path(&desk.origin()), "main"]);
        let plan = desk.plan().expect("a plan");
        assert_eq!(plan.remote_commit.as_deref(), Some(before.as_str()));
        assert_eq!(plan.addresses, [path(&pushed)]);
        assert_eq!(plan.compared_with, None);
        assert_eq!(plan.unpushed.commits, 2);
        assert_eq!(keys(&plan.unpushed), ["S-1"]);
        desk.push(&plan).expect("a push");
        assert_eq!(git(&pushed, &["rev-parse", "main"]), merged);
        assert_eq!(desk.at_origin(), merged);
    }

    #[test]
    fn with_several_push_addresses_the_first_is_compared() {
        let desk = Desk::new(&[]);
        let repo = desk.repo();
        let before = desk.at_origin();
        let first = desk.dir.path().join("first.git");
        let second = desk.dir.path().join("second.git");
        for target in [&first, &second] {
            git(
                desk.dir.path(),
                &["init", "-q", "--bare", "-b", "main", path(target)],
            );
            let tip = format!("{before}:refs/heads/main");
            git(&repo, &["push", "-q", path(target), &tip]);
        }
        for target in [&first, &second] {
            git(
                &repo,
                &["config", "--add", "remote.origin.pushurl", path(target)],
            );
        }
        let ours = commit(&repo, "ours");
        // The fetch address has the commit; the push addresses lack it.
        git(&repo, &["push", "-q", path(&desk.origin()), "main"]);
        let plan = desk.plan().expect("a plan");
        assert_eq!(
            plan.addresses,
            [path(&first).to_string(), path(&second).to_string()]
        );
        assert_eq!(plan.compared_with.as_deref(), Some(path(&first)));
        assert_eq!(plan.remote_commit.as_deref(), Some(before.as_str()));
        assert_eq!(plan.unpushed.commits, 1);
        assert_eq!(desk.at("main"), ours);
    }

    #[test]
    fn what_only_the_push_address_has_is_merged_from_there() {
        let desk = Desk::new(&[]);
        let repo = desk.repo();
        let before = desk.at_origin();
        let pushed = desk.dir.path().join("push.git");
        git(
            desk.dir.path(),
            &["init", "-q", "--bare", "-b", "main", path(&pushed)],
        );
        git(
            &repo,
            &[
                "push",
                "-q",
                path(&pushed),
                &format!("{before}:refs/heads/main"),
            ],
        );
        let other = desk.dir.path().join("other");
        git(
            desk.dir.path(),
            &["clone", "-q", path(&pushed), path(&other)],
        );
        identify(&other);
        let theirs = commit(&other, "theirs");
        git(&other, &["push", "-q", "origin", "main"]);
        git(&repo, &["config", "remote.origin.pushurl", path(&pushed)]);
        let NotPushed::Behind {
            commits, command, ..
        } = desk.why_not()
        else {
            panic!("{:?}", desk.why_not());
        };
        assert_eq!(commits, 1);
        assert!(command.contains(path(&pushed)), "{command}");
        assert!(
            rev_parse(&repo, &theirs).is_some(),
            "it was fetched from the push address"
        );
    }

    /// Have `ssh` be a program that runs `git-upload-pack` in the directory of `desk` itself, so
    /// that an `ssh` address names the bare repository next to the board's repository.
    fn with_local_ssh(desk: &Desk, repo: &Path) {
        let ssh = desk.dir.path().join("ssh");
        let root = desk.dir.path().display();
        write_fake(
            &ssh,
            format!(
                "#!/bin/sh\nfor arg do command=$arg; done\n\
                 path=${{command#*\\'}}\npath=${{path%\\'}}\npath=${{path#/}}\n\
                 case \"$command\" in\n  git-upload-pack*) ;;\n  \
                 *) echo \"unexpected ssh command: $command\" >&2; exit 1 ;;\nesac\n\
                 exec git-upload-pack '{root}/'\"$path\"\n"
            ),
        );
        git(repo, &["config", "core.sshCommand", path(&ssh)]);
    }

    #[test]
    fn a_merge_command_keeps_the_user_that_an_ssh_address_needs() {
        for address in ["git@host:push.git", "ssh://git@host/push.git"] {
            let desk = Desk::new(&[]);
            let repo = desk.repo();
            let base = desk.at_origin();
            let pushed = desk.dir.path().join("push.git");
            git(
                desk.dir.path(),
                &["init", "-q", "--bare", "-b", "main", path(&pushed)],
            );
            let tip = format!("{base}:refs/heads/main");
            git(&repo, &["push", "-q", path(&pushed), &tip]);
            let other = desk.dir.path().join("other");
            git(
                desk.dir.path(),
                &["clone", "-q", path(&pushed), path(&other)],
            );
            identify(&other);
            commit(&other, "theirs");
            git(&other, &["push", "-q", "origin", "main"]);
            git(&repo, &["config", "remote.origin.pushurl", address]);
            with_local_ssh(&desk, &repo);
            let NotPushed::Behind {
                commits, command, ..
            } = desk.why_not()
            else {
                panic!("{:?}", desk.why_not());
            };
            assert_eq!(commits, 1, "{address}");
            assert!(command.contains(address), "{address}: {command}");
            let run = process::output(Command::new("sh").args(["-c", &command]));
            assert!(
                run.expect("run it").status.success(),
                "{address}: {command}"
            );
            let log = git(&repo, &["log", "--format=%s", "main"]);
            assert!(log.contains("theirs"), "{address}: {log}");
        }
    }

    #[test]
    fn a_merge_command_hides_the_user_and_password_of_an_https_address() {
        let desk = Desk::new(&[]);
        let repo = desk.repo();
        let address = "https://alice:s3cret@host/push.git";
        git(&repo, &["config", "remote.origin.pushurl", address]);
        let target = Remote::of(&repo, "main")
            .expect("settings")
            .expect("a remote");
        let command = how_to_merge(&repo, "main", &target).expect("a command");
        assert!(command.contains("https://host/push.git"), "{command}");
        assert!(command.contains("pull --no-rebase"), "{command}");
        assert!(
            !command.contains("alice") && !command.contains("s3cret"),
            "{command}"
        );
        let waited = no_answer(&repo, &target, Failure::TimeIsUp(Duration::from_secs(60)));
        let said = waited.to_string();
        assert!(said.contains("https://host/push.git"), "{said}");
        assert!(
            !said.contains("alice") && !said.contains("s3cret"),
            "{said}"
        );
    }
}
