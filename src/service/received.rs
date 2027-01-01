//! Items that the Main Machine of a joined board has dispatched to this computer: which settings
//! count for them, and how their agents are started.
//!
//! The `start` message has put such an item on the own board and into the Start Queue there, see
//! [`super::messages`]. From then on this goes like for an item that a human has queued here
//! ([`start_queue`]): a tab starts the agent, and shows with a lock that it is at it. The
//! difference is that nothing waits its turn, that the work begins where the Main Machine says,
//! and that the Main Machine hears how it went instead of the human here.

use std::path::Path;
use std::slice;

use anyhow::{Context, bail};
use jiff::{SignedDuration, Timestamp};

use super::PreparationStep;
use super::bundle::{self, Bundle, BundleError, Destination};
use super::earlier_work::EarlierWork;
use super::finalize::{branch_is_merged, rev_parse};
use super::herdr_runs::{agent_session, recognize_link, session_on_record};
use super::incoming::move_branch;
use super::joined_boards::{get_newest, open_copy};
use super::leftovers::Leftovers;
use super::live_connection;
use super::messages::commits::{commits_of, has};
use super::messages::files::Files;
use super::refusal::{Refusal, is_cancelled_start};
use super::start::{StartOptions, StartOutcome, agent_name_base, start_queued, worktree_branch};
use super::start_queue::{self, end_interrupted, end_interrupted_with, is_interrupted};
use super::worktree::{CREATION_LIMIT, hold_worktrees, item_worktree_path};
use crate::config::{self, Config, DodConfig, WorkspaceMode, session_name};
use crate::domain::dispatch::{ReceivedDispatch, StartPayload};
use crate::domain::{Board, Item, QueuedStart, short_commit};
use crate::herdr::{Agent, Herdr, HerdrError, own_pane_id};
use crate::store::{Store, StoreError};

/// The Dispatch that an item is here for, unless that is over.
pub(super) fn current(store: &Store, item: &Item) -> Result<Option<ReceivedDispatch>, StoreError> {
    let last = store.received_dispatch(item.id)?;
    Ok(last.filter(|dispatch| !dispatch.step.is_over()))
}

/// Whether whoever calls this works on `item` of the own board `board`: from its pane, or in its
/// worktree.
///
/// The pane counts only if the link of the item is in this Herdr session. Every session numbers
/// its panes from `w1:p1`, so a pane of another one with the same id is somebody else's.
pub fn is_worked_on_by_caller(store: &Store, board: &Board, item: &Item) -> anyhow::Result<bool> {
    if item.pane_id.is_some()
        && item.pane_id == own_pane_id()
        && store.is_in_this_session(item.id)?
    {
        return Ok(true);
    }
    let worktree = item_worktree_path(board, item).and_then(|path| path.canonicalize().ok());
    let here = std::env::current_dir().and_then(|path| path.canonicalize());
    Ok(worktree.is_some_and(|worktree| here.is_ok_and(|here| here.starts_with(worktree))))
}

/// The settings that count for the item `key` of the own board `board` while it is here for its
/// Main Machine. `None` if it is not: then it is only a part of the board over there.
pub fn config_of(
    store: &Store,
    config: &Config,
    board: &Board,
    key: &str,
) -> anyhow::Result<Option<Config>> {
    let Some(item) = store.get_item(board.id, key)? else {
        return Ok(None);
    };
    let Some(dispatch) = current(store, &item)? else {
        return Ok(None);
    };
    Ok(Some(config_for(store, config, board, &dispatch.start)?))
}

/// The names under which the settings of `board` can be written in `config.toml`: its slug on
/// this computer, then, if it joined the board of another Machine, the slug it has there.
pub fn board_names(store: &Store, board: &Board) -> Result<Vec<String>, StoreError> {
    let joined = store.joined_board(board.id)?;
    let host = joined
        .map(|joined| joined.slug)
        .filter(|slug| *slug != board.slug);
    Ok(std::iter::once(board.slug.clone()).chain(host).collect())
}

/// The settings of this computer, except for what the Main Machine has decided: the Definition
/// of Done, the language, and that the item has a worktree of its own. A setup that this
/// computer has for the board wins, because only here somebody knows how that has to be done.
pub(super) fn config_for(
    store: &Store,
    config: &Config,
    board: &Board,
    start: &StartPayload,
) -> Result<Config, StoreError> {
    // The human may write either name of the board.
    let names = board_names(store, board)?;
    let own = names
        .iter()
        .filter_map(|slug| Some(&config.boards.get(slug)?.worktree));
    let setup = own.clone().find_map(|own| own.setup.clone());
    let timeout = own.clone().find_map(|own| own.setup_timeout_secs);

    let mut config = config.clone();
    config.agent_language = Some(start.language.clone());
    let own = config.boards.entry(board.slug.clone()).or_default();
    own.workspace_mode = Some(WorkspaceMode::Worktree.as_str().to_string());
    own.dod = Some(DodConfig {
        items: start.definition_of_done.clone(),
        timeout_secs: Some(start.check_timeout_secs),
        ..DodConfig::default()
    });
    // An empty one, so that the setup of all boards here does not take its place.
    own.worktree.setup = setup.or_else(|| Some(start.setup.clone().unwrap_or_default()));
    own.worktree.setup_timeout_secs = timeout;
    own.worktree.base_branch = Some(start.base.branch.clone());
    Ok(config)
}

/// Take down how hard the `item` of a Dispatch is, if the arguments of its agent depend on that.
///
/// The Dispatch does not say it, so it comes from the newest copy of the board. If there is none
/// in time, the last one has to do, and without any the item stays as it is here.
pub(super) fn learn_difficulty(
    store: &mut Store,
    board: &Board,
    item: &Item,
    options: &StartOptions,
) -> Result<(), StoreError> {
    if !options.agent_args.depend_on_difficulty() {
        return Ok(());
    }
    let Some(joined) = store.joined_board(board.id)? else {
        return Ok(());
    };
    get_newest(store, slice::from_ref(&joined));
    let copy = open_copy(store, &joined).ok().flatten();
    let there = copy.and_then(|copy| copy.store.get_item(copy.board.id, &item.key).ok()?);
    if let Some(there) = there {
        store.set_received_difficulty(item.id, there.difficulty)?;
    }
    Ok(())
}

/// How long a start keeps trying to close an earlier agent whose Herdr session does not answer,
/// before it tells the Main Machine why the item did not start.
///
/// A step of the background timer comes at least once a minute, and a read of Herdr gives up
/// after a few seconds when the computer is busy. Ten minutes gives a slow computer several steps
/// to answer, while the Main Machine hears within minutes instead of never.
const STOP_RETRY_WITHIN: SignedDuration = SignedDuration::from_mins(10);

/// Whether stopping the earlier agents has been failing since `since` for long enough.
fn stop_retry_overdue(since: &str) -> bool {
    match since.parse::<Timestamp>() {
        Ok(since) => Timestamp::now().duration_since(since) >= STOP_RETRY_WITHIN,
        Err(_) => true,
    }
}

/// What trying to stop the earlier agents of an item came to.
enum Stopped {
    /// None is left, or there was none. `true` if the item was linked to one, whose link is to
    /// be cleared now.
    Closed(bool),
    /// Herdr is busy or did not answer in time. A later step tries again.
    Later(anyhow::Error),
    /// They could not be stopped, either because waiting does not help or because
    /// [`STOP_RETRY_WITHIN`] has passed since the first failure.
    Failed { error: anyhow::Error, overdue: bool },
}

/// Try to stop the earlier agents of `item` for the start `queued`.
///
/// A Herdr session that is busy or does not answer may answer at a later step. The first failure
/// is recorded, and the steps keep trying for [`STOP_RETRY_WITHIN`], as an interrupted start
/// does before the Main Machine hears of it. What waiting cannot mend fails at once.
fn stop_earlier_agents(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    item: &Item,
    queued: &QueuedStart,
) -> Result<Stopped, StoreError> {
    let error = match stop_agents(store, herdr, board, item) {
        Ok(is_linked) => return Ok(Stopped::Closed(is_linked)),
        Err(error) => error.context("look for an earlier agent of the item"),
    };
    let may_work_later = error
        .downcast_ref::<HerdrError>()
        .is_some_and(HerdrError::is_temporary);
    if !may_work_later {
        return Ok(Stopped::Failed {
            error,
            overdue: false,
        });
    }
    let Some(since) = store.stop_failed_since(queued.id)? else {
        return Ok(Stopped::Failed {
            error,
            overdue: false,
        });
    };
    if stop_retry_overdue(&since) {
        return Ok(Stopped::Failed {
            error,
            overdue: true,
        });
    }
    Ok(Stopped::Later(error))
}

/// Why an earlier agent could not be stopped, for the Main Machine and the history.
fn stop_failed_note(prefix: &str, error: &anyhow::Error, overdue: bool) -> String {
    let waited = if overdue {
        format!(" within {} minutes", STOP_RETRY_WITHIN.as_mins())
    } else {
        String::new()
    };
    format!("{prefix}an earlier agent could not be stopped{waited}: {error:#}")
}

/// Open a tab for every item whose agent has to be started, and end the starts that were
/// interrupted. Every step calls this, so Herdr is only asked if there is something to do.
///
/// What cannot be read or written now can be at the next step.
pub(super) fn start_waiting(store: &mut Store) {
    let herdr = Herdr::new();
    for joined in store.joined_boards().unwrap_or_default() {
        let Ok(Some(board)) = store.board_by_id(joined.board_id) else {
            continue;
        };
        for (key, queued) in store.start_queue(board.id).unwrap_or_default() {
            let _ = go_on(store, &herdr, &board, &key, &queued);
        }
    }
}

fn go_on(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    key: &str,
    queued: &QueuedStart,
) -> anyhow::Result<()> {
    let Some(item) = store.get_item(board.id, key)? else {
        return Ok(());
    };
    if is_interrupted(store, queued) {
        // Before the Main Machine hears of it, and dispatches the item again.
        return match stop_earlier_agents(store, herdr, board, &item, queued)? {
            Stopped::Closed(_) => end_interrupted(store, board, queued),
            Stopped::Later(error) => Err(error),
            Stopped::Failed { error, overdue } => {
                // The earlier agent may still be running in the session that does not answer.
                // Leave it and its link alone; the human closes its pane.
                let why =
                    stop_failed_note("starting its agent was interrupted, and ", &error, overdue);
                end_interrupted_with(store, board, queued, &why)
            }
        };
    }
    if queued.is_starting() {
        return Ok(());
    }
    // Two at once would prepare the same worktree. The other one ends as soon as it sees that
    // nobody wants it any more, and calls the next step then.
    let earlier = store.earlier_starts(item.id, queued.id)?;
    if earlier
        .iter()
        .any(|id| start_queue::is_starting(store, *id))
    {
        return Ok(());
    }
    // An item that has never had a start has no earlier agent to close.
    let item = if item.linked_to().is_some() || !earlier.is_empty() {
        match stop_earlier_agents(store, herdr, board, &item, queued)? {
            Stopped::Closed(true) => store.unlink_item(board.id, &item.key)?,
            Stopped::Closed(false) => item,
            Stopped::Later(error) => return Err(error),
            Stopped::Failed { error, overdue } => {
                let why = stop_failed_note("", &error, overdue);
                store.fail_queued_start(queued.id, &why)?;
                return Ok(());
            }
        }
    } else {
        item
    };
    if !store.claim_start(board.id, queued.id, None, 0)? {
        return Ok(());
    }
    let opened = start_queue::repository(board)
        .map_err(anyhow::Error::from)
        .and_then(|repo| {
            let mode = WorkspaceMode::Worktree;
            start_queue::open_tab(store, herdr, board, &item, mode, queued, repo).with_context(
                || {
                    let session = session_name(&config::socket_path().to_string_lossy());
                    format!("cannot open a tab in the Herdr session {session}")
                },
            )
        });
    if let Err(error) = opened {
        store.clear_queued_start_tab(queued.id)?;
        store.fail_queued_start(queued.id, &format!("{error:#}"))?;
    }
    Ok(())
}

/// Start the agent of an item in the tab that was opened for it. The caller holds the lock of
/// the entry `queued`, which has left the queue if this fails.
pub(super) fn take_turn(
    store: &mut Store,
    board: &Board,
    config: &Config,
    item: &Item,
    queued: &QueuedStart,
    dispatch: &ReceivedDispatch,
    report: &mut dyn FnMut(PreparationStep),
) -> anyhow::Result<StartOutcome> {
    let error = match start(store, board, config, item, queued, dispatch, report) {
        Ok(started) => return Ok(started),
        Err(error) => error,
    };
    if is_cancelled_start(&error) {
        return Err(error);
    }
    let note = format!("{error:#}");
    if let Some(BundleError::MissingCommits(_)) = error.downcast_ref()
        && let Ok(repo) = start_queue::repository(board)
        && let Ok(commits) = commits_of(repo, &dispatch.start.base.branch)
    {
        let not_followed =
            crate::service::base_branches::not_followed_now(store, &dispatch.board, repo);
        let main_machine = (dispatch.board.as_str(), dispatch.main_machine.as_str());
        let has = has(
            main_machine,
            &commits,
            Some(&dispatch.id),
            not_followed.as_ref(),
        );
        let told = store.in_one_transaction(|handling| {
            handling.lacks_commits(dispatch, queued.id, &has, &note)
        });
        return match told {
            // Another one has come meanwhile, or none is wanted any more.
            Ok(()) | Err(StoreError::DispatchOver(_)) => Err(error),
            Err(error) => Err(error.into()),
        };
    }
    store.fail_queued_start(queued.id, &note)?;
    Err(error)
}

fn start(
    store: &mut Store,
    board: &Board,
    config: &Config,
    item: &Item,
    queued: &QueuedStart,
    dispatch: &ReceivedDispatch,
    report: &mut dyn FnMut(PreparationStep),
) -> anyhow::Result<StartOutcome> {
    let start = &dispatch.start;
    let config = config_for(store, config, board, start)?;
    let mut options = StartOptions::from_config(&config, board, Some(queued.agent.clone()))?;
    options.from_commit = Some(start.base.commit.clone());
    options.hub_base = Some(start.base.branch.clone());
    learn_difficulty(store, board, item, &options)?;

    let repo = start_queue::repository(board)?;
    take_in_commits(store, repo, dispatch)?;
    match &start.continues {
        Some(continues) => {
            let base = &start.base.commit;
            let work = EarlierWork::take_over(store, board, item, repo, continues, base)
                .context("take over the work that was done on it before")?;
            options.earlier_work = Some(work);
            options.from_commit = Some(continues.commit.clone());
        }
        None => place_branch(store, board, item, repo, &start.base.commit)?,
    }
    start_queued(store, board, item, queued.id, &options, report)
}

/// Close the panes of all agents that were started here for `item`. None of them is wanted: an
/// earlier Dispatch has brought it, or whoever started it was killed before it was on record.
/// What it has written stays in the worktree. Returns whether the item is linked to one, which is
/// gone now.
///
/// The steps belong to the Herdr session in which `watch install` was run last, and an earlier
/// agent can be in another one. It would go on in the same worktree, so the sessions in which one
/// was started are asked as well. If one that runs does not answer, that is an error.
fn stop_agents(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    item: &Item,
) -> anyhow::Result<bool> {
    let session = session_on_record(store, herdr, item)?;
    let item = &recognize_link(store, herdr, item)?;
    let is_linked = item.linked_to().is_some();
    let linked_to = store.other_session_of_item(item.id)?.filter(|_| is_linked);
    let is_linked_here = is_linked && linked_to.is_none();
    let agents = herdr.agents()?.agents;
    close_agents(
        store,
        herdr,
        board,
        item,
        &agents,
        is_linked_here,
        session.as_deref(),
    )?;

    let mut others = store.other_sessions_of_starts(item.id)?;
    others.extend(linked_to.clone().filter(|socket| !others.contains(socket)));
    for socket in others {
        let there = Herdr::in_session(&socket);
        let session = session_on_record(store, &there, item)?;
        let item = &recognize_link(store, &there, item)?;
        let is_linked_there = linked_to.as_ref() == Some(&socket);
        let closed = match there.agents() {
            Ok(list) => close_agents(
                store,
                &there,
                board,
                item,
                &list.agents,
                is_linked_there,
                session.as_deref(),
            ),
            // Its agents have ended with it.
            Err(error) if error.is_not_running() => Ok(()),
            Err(error) => Err(error.into()),
        };
        closed.with_context(|| {
            let session = session_name(&socket);
            format!("it may still be at work in the Herdr session {session}")
        })?;
    }
    Ok(is_linked)
}

/// Close the panes of those among the `agents` of a Herdr session that were started for `item`.
/// `is_linked` says whether the item is linked to a pane of that session, and `session` is the
/// agent session on record for it, if there is one.
///
/// The linked agent is confirmed as that of the item by its session, or, without one on record, by
/// the pane of the item as before. Another agent that has taken the pane of the old one is left
/// alone.
fn close_agents(
    store: &Store,
    herdr: &Herdr,
    board: &Board,
    item: &Item,
    agents: &[Agent],
    is_linked: bool,
    session: Option<&str>,
) -> anyhow::Result<()> {
    let base = agent_name_base("scrum", board, item);
    let is_of_item = |agent: &Agent| {
        let name = agent.name.as_deref().unwrap_or_default();
        let number = name.strip_prefix(&base).map(|rest| rest.strip_prefix('-'));
        let is_named = match number {
            // One that another agent had the name of is numbered.
            Some(Some(number)) => number.bytes().all(|byte| byte.is_ascii_digit()),
            Some(None) => name == base,
            None => false,
        };
        let is_linked_agent = match session {
            Some(session) => agent_session(agent).as_deref() == Some(session),
            None => item.pane_id.is_some() && agent.pane_id == item.pane_id,
        };
        is_named || (is_linked && is_linked_agent)
    };
    let panes = agents.iter().filter(|it| is_of_item(it));
    let panes: Vec<&str> = panes.filter_map(|it| it.pane_id.as_deref()).collect();
    if panes.is_empty() && !is_linked {
        return Ok(());
    }
    let worktree = item_worktree_path(board, item);
    let worktree = worktree.as_deref();
    let leftovers = Leftovers::of_item(store, herdr, board, item, &panes, worktree);
    for pane in panes {
        match herdr.pane_close(pane) {
            // It has exited meanwhile.
            Err(error) if error.is_not_found() => {}
            closed => closed.map(drop)?,
        }
    }
    leftovers.end();
    Ok(())
}

/// Have the commit that the work begins at in this repository, and at `refs/remotes/hub/` for
/// the Base Branch, which is what the agent merges in the end. Earlier Work goes to where all
/// commits of the item go that come from the Main Machine.
fn take_in_commits(store: &Store, repo: &Path, dispatch: &ReceivedDispatch) -> anyhow::Result<()> {
    let start = &dispatch.start;
    let base = &start.base;
    let to = Destination::Branch(&base.branch);
    let files = Files::of(store)?;
    let file = dispatch
        .file
        .as_deref()
        .map(|name| (files.path(name), name));
    let bundle = file.as_ref().map(|(file, sha256)| Bundle { file, sha256 });
    // Several items can arrive at once.
    let _alone = hold_worktrees(repo, CREATION_LIMIT)?;
    let bundle = match &start.continues {
        Some(work) => {
            // It contains the commit of the Base Branch, which then needs no Bundle.
            let all = Destination::Item(&start.key);
            bundle::receive(repo, bundle, work.newest(), all)?;
            None
        }
        None => bundle,
    };
    // A newer one may have been here first, and what is there must not go back.
    if let Some(newest) = rev_parse(repo, &to.reference())
        && bundle::has(repo, &base.commit)?
        && branch_is_merged(repo, &base.commit, &newest)?
    {
        return Ok(());
    }
    bundle::receive(repo, bundle, &base.commit, to)?;
    Ok(())
}

/// Have the branch of the item at `commit` if it exists already and nothing is lost by that. If
/// the item was worked on here before, the agent goes on with what is there.
fn place_branch(
    store: &Store,
    board: &Board,
    item: &Item,
    repo: &Path,
    commit: &str,
) -> anyhow::Result<()> {
    let branch = worktree_branch(board, item);
    let Some(tip) = rev_parse(repo, &format!("refs/heads/{branch}")) else {
        return Ok(());
    };
    if branch_is_merged(repo, &tip, commit)? {
        let moved = move_branch(store, board, item, repo, commit);
        if let Err(error) = moved
            && !matches!(
                error.downcast_ref(),
                Some(Refusal::UncommittedChanges { .. })
            )
        {
            return Err(error);
        }
    } else if item.base_branch.is_none() {
        bail!(
            "there is a branch {branch} in {} already, with commits that {} does not have; \
             rename or delete it",
            repo.display(),
            short_commit(commit)
        );
    }
    Ok(())
}

/// What follows once a process is done with the start of an agent here: the Main Machine hears
/// of it. A new Dispatch of the item may have waited for it.
pub(super) fn is_done(store: &Store) {
    live_connection::wake(store);
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use rusqlite::Connection;

    use super::*;
    use crate::config::TEST_HERDR_BIN;
    use crate::domain::Incoming;
    use crate::domain::dispatch::START;
    use crate::service::bundle::pack;
    use crate::service::bundle::tests::{commit, git, identify, path};
    use crate::service::moves::tests::new_item;
    use crate::store::{NewJoin, connect_to_sample_hub, link_in_session, received_from_mac};
    use crate::test_dispatch::TestDispatch;
    use crate::test_fake::write_fake;

    const BRANCH: &str = "scrum/demo/s-1";

    /// `mac` has the board `demo` and one commit, which `mini` has as well. The own board of
    /// `mini` is `demo-2`.
    struct Clones {
        dir: tempfile::TempDir,
        mac: PathBuf,
        mini: PathBuf,
        store: Store,
        board: Board,
        item: Item,
    }

    impl Clones {
        fn new() -> Self {
            let dir = tempfile::tempdir().expect("tempdir");
            let [mac, mini] = ["mac", "mini"].map(|name| dir.path().join(name));
            std::fs::create_dir(&mac).expect("mkdir");
            git(&mac, &["init", "-q", "-b", "main"]);
            identify(&mac);
            commit(&mac, "first");
            git(dir.path(), &["clone", "-q", path(&mac), path(&mini)]);
            identify(&mini);

            let mut store = Store::open(&dir.path().join("scrum.db")).expect("store");
            connect_to_sample_hub(&mut store);
            let demo = store.get_or_create_board("demo", "Demo", None);
            demo.expect("another board");
            let joins = NewJoin {
                hub_id: "b_1",
                slug: "demo",
                name: "Demo",
                main_machine_id: "m_mac",
                main_machine: "mac",
            };
            let joined = store.join_board(None, &mini, joins).expect("join");
            let board = store.board_by_id(joined.board_id).expect("look up");
            let board = board.expect("the board");
            assert_eq!(board.slug, "demo-2");
            let item = store.create_item(board.id, &new_item("work"), None);
            let item = item.expect("item");
            let item = Item {
                branch: Some(BRANCH.to_string()),
                ..item
            };
            Self {
                dir,
                mac,
                mini,
                store,
                board,
                item,
            }
        }

        /// The Dispatch of the item at the tip of `mac`, with a Bundle that leaves out what is
        /// in `theirs`.
        fn dispatch(&self, theirs: &[String]) -> ReceivedDispatch {
            let files = Files::of(&self.store).expect("a directory");
            let kept = files.keep(|to| {
                let packed = pack(&self.mac, "main", theirs, to)?;
                Ok((packed.commit, packed.sha256))
            });
            let (commit, file) = kept.expect("pack");
            let mut start = TestDispatch::default().start();
            start["base"]["commit"] = serde_json::json!(commit);
            ReceivedDispatch {
                file,
                start: serde_json::from_value(start).expect("a start"),
                ..example()
            }
        }

        fn place(&self, commit: &str) -> anyhow::Result<()> {
            place_branch(&self.store, &self.board, &self.item, &self.mini, commit)
        }

        fn tip(&self, reference: &str) -> Option<String> {
            rev_parse(&self.mini, reference)
        }
    }

    fn example() -> ReceivedDispatch {
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", None).unwrap();
        let key = received_from_mac(&mut store, &board).key;
        let item = store.get_item(board.id, &key).unwrap().expect("the item");
        let found = store.received_dispatch(item.id).expect("look up");
        found.expect("a dispatch")
    }

    /// `[boards.demo-2.worktree]` is what the own board is called here, and `[boards.demo...]`
    /// what `mac` and most people call it.
    #[test]
    fn a_setup_of_this_computer_for_the_board_wins_and_the_rest_comes_with_the_item() {
        let clones = Clones::new();
        let mut start = example().start;
        start.setup = Some("of mac".to_string());
        start.language = "zh".to_string();
        start.check_timeout_secs = 77;
        let settings = "[worktree]\nsetup = \"of all boards\"\nsetup_timeout_secs = 9\n\
                        [agent_args]\nclaude = [\"--yes\"]\n\
                        [dod]\nitems = [{ text = \"here\" }]\nenforce = \"block\"\n\
                        max_running = 3\n";
        let of = |more: &str, start: &StartPayload| {
            let config: Config = toml::from_str(&format!("{settings}{more}")).expect("settings");
            config_for(&clones.store, &config, &clones.board, start).expect("read")
        };
        let slug = clones.board.slug.as_str();
        let of_mac = of("", &start);
        let setup = of_mac.setup_for(slug);
        assert_eq!(setup.command.as_deref(), Some("of mac"));
        assert_eq!(of_mac.workspace_mode_for(slug), WorkspaceMode::Worktree);
        assert_eq!(of_mac.base_branch_for(slug).as_deref(), Some("main"));
        assert_eq!(of_mac.agent_language.as_deref(), Some("zh"));
        assert_eq!(of_mac.dod_for(slug).items, start.definition_of_done);
        assert_eq!(of_mac.dod_for(slug).timeout_secs, Some(77));
        assert_eq!(
            of_mac.max_running_checks(),
            Some(3),
            "that of this computer"
        );
        assert_eq!(of_mac.agent_args["claude"], ["--yes"]);

        for name in ["demo", "demo-2"] {
            let own = format!("[boards.{name}.worktree]\nsetup = \"of mini\"\n");
            let setup = of(&own, &start).setup_for(slug).command;
            assert_eq!(setup.as_deref(), Some("of mini"), "{name}");
        }
        start.setup = None;
        assert_eq!(of("", &start).setup_for(slug).command, None);
    }

    /// What `config list --board` shows for a joined board is what a dispatched item uses from
    /// the same `config.toml`, whichever of its two names the setting is written under.
    #[test]
    fn config_list_shows_the_setup_that_a_dispatched_item_uses() {
        use crate::service::settings::SettingsFile;

        let clones = Clones::new();
        let names = board_names(&clones.store, &clones.board).expect("names");
        assert_eq!(names, ["demo-2", "demo"]);
        let slugs: Vec<&str> = names.iter().map(String::as_str).collect();
        let start = example().start;
        let dir = tempfile::tempdir().expect("tempdir");
        let cases = [
            (
                "[boards.demo.worktree]\nsetup = \"of host\"\nsetup_timeout_secs = 33\n",
                ("of host", 33, "[boards.demo]", "[boards.demo]"),
            ),
            (
                "[boards.demo-2.worktree]\nsetup = \"of local\"\nsetup_timeout_secs = 12\n",
                ("of local", 12, "[boards.demo-2]", "[boards.demo-2]"),
            ),
            (
                "[boards.demo.worktree]\nsetup = \"of host\"\nsetup_timeout_secs = 33\n\
                 [boards.demo-2.worktree]\nsetup = \"of local\"\nsetup_timeout_secs = 12\n",
                ("of local", 12, "[boards.demo-2]", "[boards.demo-2]"),
            ),
            (
                "[boards.demo.worktree]\nsetup_timeout_secs = 33\n\
                 [boards.demo-2.worktree]\nsetup = \"of local\"\n",
                ("of local", 33, "[boards.demo-2]", "[boards.demo]"),
            ),
        ];
        for (index, (text, (setup, timeout, setup_from, timeout_from))) in
            cases.into_iter().enumerate()
        {
            let path = dir.path().join(format!("config-{index}.toml"));
            std::fs::write(&path, text).expect("write");
            let file = SettingsFile::read(&path);
            let config: Config = toml::from_str(text).expect("settings");
            let of = config_for(&clones.store, &config, &clones.board, &start).expect("read");
            let own = of.setup_for(&clones.board.slug);
            assert_eq!(own.command.as_deref(), Some(setup), "{text}");
            assert_eq!(own.timeout.as_secs(), timeout, "{text}");

            let shown = |name: &str| {
                let mut settings = file.settings(&slugs, Some(name)).expect(name);
                assert_eq!(settings.len(), 1);
                settings.remove(0).now
            };
            let listed = shown("worktree.setup");
            let value = listed.value.as_ref().and_then(|value| value.as_str());
            assert_eq!(value, Some(setup), "{text}");
            let source = listed.source.expect("source").as_text();
            assert_eq!(source, setup_from, "{text}");
            let listed = shown("worktree.setup_timeout_secs");
            let value = listed.value.as_ref().and_then(|value| value.as_integer());
            assert_eq!(value, Some(timeout as i64), "{text}");
            let source = listed.source.expect("source").as_text();
            assert_eq!(source, timeout_from, "{text}");
        }
    }

    #[test]
    fn the_work_begins_at_the_commit_of_the_main_machine_and_nothing_is_lost() {
        let mut clones = Clones::new();
        let old = clones.tip("main").expect("a commit");
        let new = commit(&clones.mac, "new");
        let dispatch = clones.dispatch(std::slice::from_ref(&old));
        take_in_commits(&clones.store, &clones.mini, &dispatch).expect("take in");
        assert_eq!(clones.tip("refs/remotes/hub/main"), Some(new.clone()));
        assert_eq!(clones.tip("main"), Some(old.clone()));

        clones.place(&new).expect("there is no branch yet");
        assert_eq!(clones.tip(BRANCH), None);
        git(&clones.mini, &["branch", BRANCH, &old]);
        clones.place(&new).expect("move it");
        assert_eq!(clones.tip(BRANCH), Some(new.clone()));

        // Somebody has changed something in the worktree of the item meanwhile.
        git(&clones.mini, &["branch", "--force", BRANCH, &old]);
        let worktree = clones.dir.path().join("worktree");
        let add = ["worktree", "add", "-q", path(&worktree), BRANCH];
        git(&clones.mini, &add);
        let error = clones
            .place(&new)
            .expect_err("it is a checkout of the human");
        assert!(matches!(
            error.downcast_ref(),
            Some(Refusal::InCheckoutOfOthers { .. })
        ));
        clones
            .store
            .record_worktree(clones.item.id, &worktree)
            .expect("the board has created it");
        std::fs::write(worktree.join("draft"), "").expect("write");
        clones.place(&new).expect("go on with that");
        assert_eq!(clones.tip(BRANCH), Some(old));
        std::fs::remove_file(worktree.join("draft")).expect("remove");
        clones.place(&new).expect("move it");
        assert_eq!(clones.tip(BRANCH), Some(new.clone()));

        // Commits that are not at the Main Machine: nobody knows whose they are, unless the
        // item was worked on here before.
        let own = commit(&worktree, "own");
        let newer = commit(&clones.mac, "newer");
        let dispatch = clones.dispatch(&[new]);
        take_in_commits(&clones.store, &clones.mini, &dispatch).expect("take in");
        let refused = clones.place(&newer).expect_err("refused");
        let refused = refused.to_string();
        assert!(
            refused.contains("there is a branch scrum/demo/s-1 in "),
            "{refused}"
        );
        let mut clones = clones;
        clones.item.base_branch = Some("main".to_string());
        clones.place(&newer).expect("go on");
        assert_eq!(clones.tip(BRANCH), Some(own));
    }

    /// Two items can be on their way at once, and arrive the other way round.
    #[test]
    fn an_older_dispatch_does_not_take_the_base_branch_back() {
        let clones = Clones::new();
        let first = clones.tip("main").expect("a commit");
        let older = commit(&clones.mac, "older");
        let of_older = clones.dispatch(std::slice::from_ref(&first));
        let newer = commit(&clones.mac, "newer");
        let of_newer = clones.dispatch(&[first]);
        for dispatch in [&of_newer, &of_older] {
            take_in_commits(&clones.store, &clones.mini, dispatch).expect("take in");
            assert_eq!(clones.tip("refs/remotes/hub/main"), Some(newer.clone()));
        }
        assert!(bundle::has(&clones.mini, &older).expect("look up"));

        // This one builds on a commit that never came here.
        commit(&clones.mac, "lost");
        let lost = git(&clones.mac, &["rev-parse", "main"]);
        commit(&clones.mac, "last");
        let of_last = clones.dispatch(&[lost]);
        let error = take_in_commits(&clones.store, &clones.mini, &of_last);
        let error = error.expect_err("it lacks a commit");
        assert!(
            matches!(error.downcast_ref(), Some(BundleError::MissingCommits(_))),
            "{error:#}"
        );
        let here = commits_of(&clones.mini, "main").expect("the commits here");
        assert!(here.contains(&newer), "{here:?}");
    }

    /// Who is there depends on the Herdr session, whose name is that of the directory of its
    /// socket. The file with the name of a session says how that is.
    const HERDR: &str = r#"#!/bin/sh
here="${0%/*}"
session=$(basename "$(dirname "$HERDR_SOCKET_PATH")")
echo "$session $*" >> "$here/calls"
case "$(cat "$here/$session" 2>/dev/null)" in
  busy) echo '{"error":{"code":"busy","message":"try again"}}' >&2; exit 1 ;;
  broken) echo '{"error":{"code":"unexpected","message":"broken"}}' >&2; exit 1 ;;
  slow) sleep 0.05 ;;
  ended) echo '{"error":{"code":"server_not_running","message":"no server"}}' >&2; exit 1 ;;
esac
case "$1 $2" in
  "agent list")
    if [ -f "$here/${session}-agents" ]; then
      cat "$here/${session}-agents"
    else
      case "$session" in
        old) echo '{"result":{"agents":[{"name":"scrum-demo-2-s-1","pane_id":"w1:p1"}]}}' ;;
        *) echo '{"result":{"agents":[{"name":"of the user","pane_id":"w1:p1"}]}}' ;;
      esac
    fi ;;
  *) echo '{"result":{}}' ;;
esac
"#;

    const OLD: &str = "/sessions/old/herdr.sock";

    /// S-1 is dispatched to `mini`, and it is its turn to start. In the Herdr session `old`,
    /// where `watch install` was run first, the agent of an earlier Dispatch is at work.
    struct Again {
        clones: Clones,
        item: Item,
    }

    impl Again {
        /// If not `is_linked`, whoever started that agent was killed before it was on record.
        fn new(is_linked: bool) -> Self {
            let mut clones = Clones::new();
            let dir = clones.dir.path();
            write_fake(dir.join("herdr"), HERDR);
            let herdr = dir.join("herdr").to_string_lossy().into_owned();
            TEST_HERDR_BIN.set(herdr);

            let board = clones.board.id;
            arrive(&mut clones.store, board, 1);
            let turn = clones.turn();
            let claimed = clones.store.claim_start(board, turn.id, None, 0);
            assert!(claimed.expect("claim"));
            let database = Connection::open(dir.join("scrum.db")).expect("open");
            let there = "UPDATE queued_start SET herdr_socket = ?1";
            database.execute(there, [OLD]).expect("move the start");
            if is_linked {
                let is_over = "UPDATE queued_start SET state = 'started'";
                database.execute(is_over, []).expect("end the turn");
                let name = "scrum-demo-2-s-1";
                let link =
                    clones
                        .store
                        .start_item_link(board, "S-1", "w1", "w1:p1", Some("w1:t1"), name);
                let linked = link.expect("link");
                link_in_session(&clones.store, linked.id, Some(OLD));
            }
            arrive(&mut clones.store, board, 2);
            let turn = clones.turn();
            let claimed = clones.store.claim_start(board, turn.id, None, 0);
            assert!(claimed.expect("claim"));
            let item = clones.store.get_item(board, "S-1").expect("look up");
            let item = item.expect("the item");
            assert_eq!(item.linked_to().is_some(), is_linked);
            Self { clones, item }
        }

        /// The second start has not been claimed yet, as the steps find it in the queue.
        fn waiting(self) -> Self {
            let turn = self.clones.turn();
            self.clones.store.release_start(turn.id).expect("release");
            self
        }

        fn session_is(&self, session: &str, how: &str) {
            std::fs::write(self.clones.dir.path().join(session), how).expect("write");
        }

        /// What Herdr lists in `session`, instead of what that session says there by default.
        fn agents_are(&self, session: &str, agents: serde_json::Value) {
            let list = serde_json::json!({ "result": { "agents": agents } });
            let name = format!("{session}-agents");
            std::fs::write(self.clones.dir.path().join(name), list.to_string()).expect("write");
        }

        /// Record `session` as that of the linked agent, which stays linked in the session `old`.
        fn linked_with_session(&mut self, session: &str) {
            let board = self.clones.board.id;
            let linked = self.clones.store.link_item_with_session(
                board,
                "S-1",
                Some("w1"),
                Some("w1:p1"),
                Some("w1:t1"),
                Some("scrum-demo-2-s-1"),
                Some(session),
            );
            let linked = linked.expect("record the session");
            link_in_session(&self.clones.store, linked.id, Some(OLD));
        }

        /// Whoever was starting the agent was killed: the entry has been open for long.
        fn interrupted(&self) {
            let database = Connection::open(self.clones.dir.path().join("scrum.db"));
            let database = database.expect("open");
            database
                .execute(
                    "UPDATE queued_start SET opened_at = '2026-01-01T00:00:00Z'",
                    [],
                )
                .expect("age the start");
        }

        /// Age since when stopping the earlier agents has been failing.
        fn stop_failed_long_ago(&self) {
            let database = Connection::open(self.clones.dir.path().join("scrum.db"));
            let database = database.expect("open");
            database
                .execute(
                    "UPDATE queued_start SET stop_failed_at = '2026-01-01T00:00:00Z'",
                    [],
                )
                .expect("age the failure");
        }

        fn go_on(&mut self) -> anyhow::Result<()> {
            let board = self.clones.board.clone();
            let turn = self.clones.turn();
            let herdr = Herdr::new();
            go_on(&mut self.clones.store, &herdr, &board, "S-1", &turn)
        }

        /// The panes that were closed, each with its session.
        fn closed(&self) -> Vec<String> {
            let calls = std::fs::read_to_string(self.clones.dir.path().join("calls"));
            let calls = calls.expect("Herdr was asked");
            let close = calls.lines().filter(|call| call.contains(" pane close "));
            close.map(str::to_string).collect()
        }

        fn stop_agents(&mut self) -> anyhow::Result<bool> {
            let Clones { store, board, .. } = &mut self.clones;
            stop_agents(store, &Herdr::new(), board, &self.item)
        }
    }

    impl Clones {
        fn turn(&self) -> QueuedStart {
            let mut queue = self.store.start_queue(self.board.id).expect("the queue");
            assert_eq!(queue.len(), 1, "{queue:?}");
            queue.remove(0).1
        }
    }

    /// Dispatch number `number` of S-1 arrives.
    fn arrive(store: &mut Store, board: i64, number: usize) {
        let dispatch = TestDispatch {
            id: format!("d-{number}"),
            ..TestDispatch::default()
        };
        let message = Incoming {
            payload: dispatch.start(),
            id: dispatch.id,
            board: dispatch.board,
            from: dispatch.main_machine,
            kind: START.to_string(),
            sent_at: "2026-12-28T09:00:00Z".to_string(),
            ..Incoming::default()
        };
        let arrived = store.in_one_transaction(|handling| {
            let dispatch = handling.receive_start(&message)?.expect("understood");
            handling.have_started(board, &dispatch)
        });
        arrived.expect("handle");
    }

    /// It would go on in the same worktree next to the new one. The pane with the same id in
    /// this session is somebody else's.
    #[test]
    fn an_earlier_agent_in_another_herdr_session_is_closed_as_well() {
        for is_linked in [true, false] {
            let mut again = Again::new(is_linked);
            assert_eq!(again.stop_agents().expect("stop"), is_linked);
            assert_eq!(again.closed(), ["old pane close w1:p1"], "{is_linked}");

            let mut again = Again::new(is_linked);
            again.session_is("old", "ended");
            assert_eq!(again.stop_agents().expect("it has ended"), is_linked);
            assert_eq!(again.closed(), [""; 0], "{is_linked}");
        }
    }

    /// The linked agent is the same by its session, also after it was renamed and moved.
    #[test]
    fn a_linked_agent_after_a_rename_and_a_move_is_stopped_here() {
        let mut again = Again::new(true);
        again.linked_with_session("5f0c");
        again.agents_are(
            "old",
            serde_json::json!([
                {"name": "helper", "pane_id": "w9:p4", "agent_session": {"value": "5f0c"}},
                {"name": "other", "pane_id": "w9:p5", "agent_session": {"value": "9a1"}},
            ]),
        );

        assert!(again.stop_agents().expect("stop"));
        assert_eq!(again.closed(), ["old pane close w9:p4"]);
    }

    /// Another agent that has taken the pane of the linked one is not stopped here.
    #[test]
    fn an_agent_that_has_taken_the_pane_of_the_linked_one_is_not_stopped_here() {
        let mut again = Again::new(true);
        again.linked_with_session("5f0c");
        again.agents_are(
            "old",
            serde_json::json!([
                {"name": "of the user", "pane_id": "w1:p1", "agent_session": {"value": "9a1"}},
            ]),
        );

        assert!(again.stop_agents().expect("stop"));
        assert_eq!(again.closed(), [""; 0]);
    }

    /// No other agent starts while an earlier agent in another Herdr session cannot be closed.
    /// The session may be busy for a moment, so the start waits and the Main Machine is not told
    /// yet. After the same time as for an interrupted start, it hears why.
    #[test]
    fn nothing_starts_while_an_earlier_agent_in_another_herdr_session_cannot_be_closed() {
        for is_linked in [true, false] {
            let mut again = Again::new(is_linked).waiting();
            again.session_is("old", "busy");
            assert!(again.go_on().is_err());
            let answers = again.clones.store.outgoing_messages().expect("list");
            assert!(answers.iter().all(|answer| &*answer.kind != "not_started"));
            let calls = std::fs::read_to_string(again.clones.dir.path().join("calls"));
            let calls = calls.expect("Herdr was asked");
            assert!(!calls.contains("agent start"), "{calls}");
            assert!(!calls.contains("pane run"), "{calls}");
            let board = again.clones.board.id;
            let queue = again.clones.store.start_queue(board).expect("queue");
            assert_eq!(queue.len(), 1);
            assert_eq!(queue[0].1.starting_since, None, "it is not claimed yet");
            let now = again.clones.store.get_item(board, "S-1").expect("look up");
            let now = now.expect("the item");
            assert_eq!(now.linked_to().is_some(), is_linked, "its link stays");
            // A later step still waits.
            assert!(again.go_on().is_err());
            let answers = again.clones.store.outgoing_messages().expect("list");
            assert!(answers.iter().all(|answer| &*answer.kind != "not_started"));

            again.stop_failed_long_ago();
            again.go_on().expect("it gives up");
            let answers = again.clones.store.outgoing_messages().expect("list");
            let answer = answers.last().expect("an answer");
            let payload: serde_json::Value = serde_json::from_str(&answer.payload).expect("json");
            assert_eq!(
                (&*answer.kind, &payload["dispatch"]),
                ("not_started", &"d-2".into())
            );
            let why = payload["reason"].as_str().expect("a reason");
            for part in [
                "earlier agent",
                "within 10 minutes",
                "in the Herdr session old",
                "try again",
            ] {
                assert!(why.contains(part), "no {part:?} in {why}");
            }
            assert_eq!(again.closed(), [""; 0], "{is_linked}");
            let now = again.clones.store.get_item(board, "S-1").expect("look up");
            let now = now.expect("the item");
            assert_eq!(now.linked_to().is_some(), is_linked, "its link stays");
            let queue = again.clones.store.start_queue(board).expect("queue");
            assert!(queue.is_empty(), "{queue:?}");
        }
    }

    /// An error that waiting does not mend is reported at once, also for an interrupted start.
    #[test]
    fn a_start_is_told_at_once_when_the_earlier_agent_will_never_be_stopped() {
        for is_interrupted in [false, true] {
            for is_linked in [true, false] {
                let mut again = Again::new(is_linked);
                let turn = again.clones.turn();
                let id = turn.id;
                if is_interrupted {
                    again.interrupted();
                } else {
                    again.clones.store.release_start(id).expect("release");
                }
                again.session_is("old", "broken");
                again.go_on().expect("it is reported at once");
                let answers = again.clones.store.outgoing_messages().expect("list");
                let answer = answers.last().expect("an answer");
                let payload: serde_json::Value =
                    serde_json::from_str(&answer.payload).expect("json");
                assert_eq!(
                    (&*answer.kind, &payload["dispatch"]),
                    ("not_started", &"d-2".into())
                );
                let why = payload["reason"].as_str().expect("a reason");
                for part in [
                    "earlier agent",
                    "in the Herdr session old",
                    "unexpected: broken",
                ] {
                    assert!(why.contains(part), "no {part:?} in {why}");
                }
                if is_interrupted {
                    assert!(why.contains("starting its agent was interrupted"), "{why}");
                }
                assert!(!why.contains("within 10 minutes"), "{why}");
                let database =
                    Connection::open(again.clones.dir.path().join("scrum.db")).expect("open");
                let since: Option<String> = database
                    .query_row(
                        "SELECT stop_failed_at FROM queued_start WHERE id = ?1",
                        [id],
                        |row| row.get(0),
                    )
                    .expect("query");
                assert_eq!(since, None, "waiting would not help");
                assert_eq!(again.closed(), [""; 0]);
                let board = again.clones.board.id;
                let queue = again.clones.store.start_queue(board).expect("queue");
                assert!(queue.is_empty(), "{queue:?}");
            }
        }
    }

    /// The earlier agent never answers. After a while the Main Machine hears why the item did
    /// not start, and the agent that may still be at work is left alone.
    #[test]
    fn a_start_whose_earlier_agent_never_answers_is_told_after_a_while() {
        for is_linked in [true, false] {
            let mut again = Again::new(is_linked);
            again.interrupted();
            again.session_is("old", "busy");
            assert!(again.go_on().is_err());
            let answers = again.clones.store.outgoing_messages().expect("list");
            assert!(answers.iter().all(|answer| &*answer.kind != "not_started"));

            again.stop_failed_long_ago();
            again.go_on().expect("it gives up");
            let answers = again.clones.store.outgoing_messages().expect("list");
            let answer = answers.last().expect("an answer");
            let payload: serde_json::Value = serde_json::from_str(&answer.payload).expect("json");
            assert_eq!(
                (&*answer.kind, &payload["dispatch"]),
                ("not_started", &"d-2".into())
            );
            let why = payload["reason"].as_str().expect("a reason");
            for part in [
                "starting its agent was interrupted",
                "earlier agent",
                "within 10 minutes",
                "in the Herdr session old",
                "try again",
            ] {
                assert!(why.contains(part), "no {part:?} in {why}");
            }
            assert_eq!(again.closed(), [""; 0], "{is_linked}");
            let board = again.clones.board.id;
            let now = again.clones.store.get_item(board, "S-1").expect("look up");
            let now = now.expect("the item");
            assert_eq!(now.linked_to().is_some(), is_linked, "its link stays");
            let queue = again.clones.store.start_queue(board).expect("queue");
            assert!(queue.is_empty(), "{queue:?}");
        }
    }

    /// The session answers slowly on a later step. The cleanup then goes on as usual.
    #[test]
    fn a_slow_earlier_agent_is_closed_on_a_later_try() {
        for is_linked in [true, false] {
            let mut again = Again::new(is_linked);
            again.interrupted();
            again.session_is("old", "busy");
            assert!(again.go_on().is_err());
            let answers = again.clones.store.outgoing_messages().expect("list");
            assert!(answers.iter().all(|answer| &*answer.kind != "not_started"));

            again.session_is("old", "slow");
            again.go_on().expect("it goes on");
            assert_eq!(again.closed(), ["old pane close w1:p1"], "{is_linked}");
            let answers = again.clones.store.outgoing_messages().expect("list");
            let answer = answers.last().expect("an answer");
            let payload: serde_json::Value = serde_json::from_str(&answer.payload).expect("json");
            assert_eq!(
                (&*answer.kind, &payload["dispatch"]),
                ("not_started", &"d-2".into())
            );
            assert_eq!(payload["reason"], QueuedStart::INTERRUPTED);
            let board = again.clones.board.id;
            let queue = again.clones.store.start_queue(board).expect("queue");
            assert!(queue.is_empty(), "{queue:?}");
        }
    }
}
