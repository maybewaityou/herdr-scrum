//! `sync`, once or again and again: it takes over the states of agents and does all that happens to
//! a board by itself.

use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};
use serde::Serialize;

use crate::cli::SyncArgs;
use crate::commands::context::{Ctx, resolve_board};
use crate::config::Config;
use crate::domain::{AgentRole, Board, EventKind, Message, Status};
use crate::herdr::{Agent, Herdr};
use crate::output;
use crate::service::auto_review::{self, Notice};
use crate::service::facilitator::facilitate;
use crate::service::flow::{TimeboxOutcome, enforce_timebox, timebox_reminder_due};
use crate::service::notify::{Undelivered, announce, notification_title, notify};
use crate::service::warnings as own_warnings;
use crate::service::watch::hold_watcher;
use crate::service::{
    AgentChanges, AgentSync, auto_backup, cleanup_finished_rounds, queue, refresh_board_badges,
    release_items, sync_agents, truncate_output, uncommitted_review_warning,
};
use crate::store::{AgentStateUpdate, AgentSyncChange, Store};

const DEFAULT_INTERVAL: Duration = Duration::from_secs(10);
const MIN_INTERVAL: Duration = Duration::from_secs(1);
const MAX_INTERVAL: Duration = Duration::from_secs(3600);

pub fn run(args: SyncArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    if let Some(ms) = args.after_ms {
        std::thread::sleep(Duration::from_millis(ms));
    }
    let mut store = Store::open_default().context("open scrum database")?;
    let target = if args.all_boards {
        Target::AllBoards
    } else {
        Target::Board(Box::new(resolve_board(&mut store, ctx)?.board))
    };
    let config = &with_flags(ctx.config, &args);
    let interval = match args.interval.as_deref() {
        Some(value) => parse_interval(value)?,
        None => DEFAULT_INTERVAL,
    };

    if args.watch {
        return watch(&mut store, &target, &args, config, interval);
    }

    let boards = target.boards(&store)?;
    let sync = sync_agents(&mut store, &Herdr::new(), config, &boards)?;
    let mut json_changes = Vec::new();
    for (board, changes) in boards.into_iter().zip(sync.boards) {
        let label = target.label(&board);
        let outcome = finish_sync(&mut store, &board, config, changes?, &sync.updates)?;
        for warning in &outcome.warnings {
            eprintln!("warning: {}{warning}", prefix(label));
        }
        print_notices(&outcome.review_notices, label, args.json);
        if let Some(timebox) = &outcome.timebox {
            eprintln!("warning: {}{}", prefix(label), timebox.message());
        }
        if !outcome.is_joined
            && let Err(error) = auto_backup(&store, &board, &config.backup)
        {
            eprintln!("backup: {}{error}", prefix(label));
        }
        let changes = &outcome.changes;
        if args.capture {
            capture_changed(&mut store, &board, &changes.items);
        }
        if args.json {
            for line in json_lines(&changes.items, label) {
                json_changes.push(serde_json::to_value(line)?);
            }
            for line in round_lines(changes) {
                eprintln!("{}{line}", prefix(label));
            }
        } else {
            if changes.is_empty() {
                println!("{}no agent-driven status changes", prefix(label));
            }
            print_changes(changes, label);
            println!(
                "{}updated badges on {} item(s)",
                prefix(label),
                outcome.badged
            );
        }
        // What the sync has changed is still worth reporting.
        if !outcome.is_joined
            && let Err(error) = run_facilitator(&mut store, &board, config, &sync.agents, args.json)
        {
            eprintln!("warning: {}{error:#}", prefix(label));
        }
    }

    if args.json {
        println!("{}", serde_json::to_string_pretty(&json_changes)?);
    }
    Ok(())
}

/// The config with what the flags of this `sync` turn on.
fn with_flags(config: &Config, args: &SyncArgs) -> Config {
    let mut config = config.clone();
    config.notifications.enabled |= args.notify;
    config
}

/// The board that a `sync` was started for does not exist any more. A new board may have
/// its id by now, and its slug as well.
#[derive(Debug, thiserror::Error)]
#[error("board {0} has been deleted; there is nothing left to sync")]
struct BoardDeleted(String);

/// The boards one `sync` covers.
enum Target {
    Board(Box<Board>),
    /// `--all-boards`: re-listed on every poll so new boards are picked up.
    AllBoards,
}

impl Target {
    /// The boards as they are now. Every poll asks anew, because a board can be deleted
    /// at any time; for a single one, that is the error [`BoardDeleted`].
    ///
    /// Those with the board of another Machine in their place are left out, unless that has
    /// dispatched items to this computer, see [`finish_received`].
    fn boards(&self, store: &Store) -> anyhow::Result<Vec<Board>> {
        let mut boards = match self {
            Target::Board(board) if !store.has_board(board)? => {
                return Err(BoardDeleted(board.slug.clone()).into());
            }
            Target::Board(board) => vec![(**board).clone()],
            Target::AllBoards => store.list_boards()?,
        };
        for joined in store.joined_boards()? {
            if !store.has_items(joined.board_id)? {
                boards.retain(|board| board.id != joined.board_id);
            }
        }
        Ok(boards)
    }

    /// The board name shown in output; only needed when one process covers
    /// several boards.
    fn label<'a>(&self, board: &'a Board) -> Option<&'a str> {
        match self {
            Target::Board(_) => None,
            Target::AllBoards => Some(board.slug.as_str()),
        }
    }

    fn board(&self) -> Option<&Board> {
        match self {
            Target::Board(board) => Some(board),
            Target::AllBoards => None,
        }
    }

    fn describe(&self) -> String {
        match self {
            Target::Board(board) => board.slug.clone(),
            Target::AllBoards => "all boards".to_string(),
        }
    }
}

fn prefix(label: Option<&str>) -> String {
    label.map(|label| format!("[{label}] ")).unwrap_or_default()
}

struct SyncOutcome {
    /// The board belongs to another Machine, and only agents that work for that are here.
    is_joined: bool,
    changes: AgentChanges,
    badged: usize,
    /// What Automatic Review and the Merge Queue did on the board.
    review_notices: Vec<Notice>,
    /// Non-fatal notices, for example uncommitted worktree changes entering Review.
    warnings: Vec<Message>,
    /// The active sprint ran past its timebox (or was auto-closed).
    timebox: Option<TimeboxOutcome>,
}

/// Everything a sync does for a board besides applying the agent states.
fn finish_sync(
    store: &mut Store,
    board: &Board,
    config: &Config,
    changes: AgentChanges,
    agents: &[AgentStateUpdate],
) -> anyhow::Result<SyncOutcome> {
    if store.joined_board(board.id)?.is_some() {
        return finish_received(store, board, config, changes);
    }
    let herdr = Herdr::new();
    let mode = config.workspace_mode_for(&board.slug);
    let mut warnings = review_warnings(store, board, config, &changes.items);
    // Release tabs of rounds that just reached a terminal state. Done before
    // badge refresh so an emptied shared workspace is not written to again.
    if let Err(error) = cleanup_finished_rounds(store, &herdr, board) {
        warnings.push(own_warnings::round_cleanup_failed(&format!("{error:#}")));
    }
    let mut progress = auto_review::advance(store, &herdr, board, config, agents)?;
    progress.append(queue::advance(store, &herdr, board, config));
    warnings.extend(progress.warnings);
    warnings.extend(announce(store, board, config, Undelivered::Drop));
    // Best effort: a snapshot failure must not break agent syncing. Taken
    // before a timebox auto-close so the last day is recorded.
    let _ = store.snapshot_sprint(board.id);
    let timebox = match enforce_timebox(store, board, config, ZonedDateTime::now().date()) {
        Ok(timebox) => timebox,
        Err(error) => {
            warnings.push(own_warnings::timebox_failed(&format!("{error:#}")));
            None
        }
    };
    if let Some(TimeboxOutcome::Closed(summary)) = &timebox {
        let left_open = release_items(&herdr, store, &summary.carryover, mode);
        warnings.extend(left_open.messages());
    }
    let badged = refresh_board_badges(store, board, config)?;
    Ok(SyncOutcome {
        is_joined: false,
        changes,
        badged,
        review_notices: progress.notices,
        warnings,
        timebox,
    })
}

/// The same for a joined board, where nothing is of interest but the agents of the items that
/// came from its Main Machine. That Machine reviews and merges them, closes the sprint, sends
/// the reminders and makes the backups.
fn finish_received(
    store: &mut Store,
    board: &Board,
    config: &Config,
    changes: AgentChanges,
) -> anyhow::Result<SyncOutcome> {
    let mut warnings = review_warnings(store, board, config, &changes.items);
    if let Err(error) = cleanup_finished_rounds(store, &Herdr::new(), board) {
        warnings.push(own_warnings::round_cleanup_failed(&format!("{error:#}")));
    }
    let badged = refresh_board_badges(store, board, config)?;
    Ok(SyncOutcome {
        is_joined: true,
        changes,
        badged,
        review_notices: Vec::new(),
        warnings,
        timebox: None,
    })
}

/// Entering Review in worktree mode only merges what was committed; warn
/// (without blocking) when the item's checkout still has uncommitted work.
/// `config` is that of this computer.
pub(super) fn review_warnings(
    store: &Store,
    board: &Board,
    config: &Config,
    changes: &[AgentSyncChange],
) -> Vec<Message> {
    changes
        .iter()
        .filter(|change| change.to == Status::Review && change.waiting.is_none())
        .filter_map(|change| store.get_item(board.id, &change.key).ok().flatten())
        .filter_map(|item| {
            let mode = crate::service::worktree::mode_of_the_work_in(store, board, config, &item);
            uncommitted_review_warning(board, &item, Status::Review, mode)
        })
        .collect()
}

/// Poll forever, or until the only board is deleted. A transient Herdr failure is
/// reported and retried instead of killing the watcher.
///
/// Every poll is its own operation and re-reads the plugin config, so edits
/// (workspace mode, timebox, notifications, facilitator) apply without
/// restarting the watcher. A config that stops parsing keeps the last good one.
///
/// The event hook usually gets to a change first. The watcher therefore reports
/// everything recorded since its previous poll, not only what it changed itself.
fn watch(
    store: &mut Store,
    target: &Target,
    args: &SyncArgs,
    config: &Config,
    interval: Duration,
) -> anyhow::Result<()> {
    let mut config = config.clone();
    if !args.json {
        println!(
            "watching {} every {} · Ctrl-C to stop",
            target.describe(),
            format_interval(interval)
        );
    }

    // Only for `doctor`, which would miss this watcher without it.
    let _running = hold_watcher(store, target.board())
        .inspect_err(|error| eprintln!("warning: `doctor` will not see this watcher: {error}"));

    let herdr = Herdr::new();
    let mut last_event = store.last_event_id()?;
    let mut polls = 0u32;
    loop {
        if polls > 0 {
            match Config::try_load() {
                Ok(fresh) => config = with_flags(&fresh, args),
                Err(error) => {
                    config.settings_unreadable = true;
                    eprintln!(
                        "config: {error}; keeping the previous config; dispatch, queued starts \
                         and Base Branch reporting are paused until config.toml is corrected"
                    );
                }
            }
        }
        match poll(store, &herdr, &config, target, &mut last_event) {
            Ok((sync, boards)) => {
                for poll in boards {
                    let prefix = prefix(target.label(&poll.board));
                    if let Err(error) = watch_board(store, poll, target, args, &config, &sync) {
                        eprintln!("sync: {prefix}{error:#}");
                    }
                }
            }
            Err(error) if error.is::<BoardDeleted>() => return Err(error),
            Err(error) => eprintln!("sync: {error:#}"),
        }
        polls += 1;
        if args.polls.is_some_and(|max| polls >= max) {
            return Ok(());
        }
        // This command has no other end. It is there to show what happens, and without a
        // reader it would go on unseen, and keep `sync --watch | head` waiting.
        if output::stdout().is_lost() || output::stderr().is_lost() {
            return Ok(());
        }
        if !output::stdout().wait_while_read(interval) {
            return Ok(());
        }
    }
}

/// The sync of the Background Timer: one poll of `sync --watch --all-boards`.
/// A board that fails does not keep the others from being synced.
pub(super) fn sync_all_once(store: &mut Store, config: &Config) -> anyhow::Result<()> {
    let target = Target::AllBoards;
    let args = SyncArgs::default();
    let mut last_event = store.last_event_id()?;
    let (sync, boards) = poll(store, &Herdr::new(), config, &target, &mut last_event)?;
    let mut errors = Vec::new();
    for poll in boards {
        let slug = poll.board.slug.clone();
        if let Err(error) = watch_board(store, poll, &target, &args, config, &sync) {
            errors.push(format!("[{slug}] {error:#}"));
        }
    }
    if !errors.is_empty() {
        bail!(errors.join("; "));
    }
    Ok(())
}

/// What one watch poll found on a board.
struct BoardPoll {
    board: Board,
    changes: anyhow::Result<AgentChanges>,
    /// Every change since the previous poll, including those in `changes`.
    recorded: Vec<AgentSyncChange>,
}

/// Apply the agent states and collect what has been recorded after the event
/// `last_event`, by this process or another one.
fn poll(
    store: &mut Store,
    herdr: &Herdr,
    config: &Config,
    target: &Target,
    last_event: &mut i64,
) -> anyhow::Result<(AgentSync, Vec<BoardPoll>)> {
    let boards = target.boards(store)?;
    // A deleted board takes its events along, and their ids are given out again.
    *last_event = store.last_event_id()?.min(*last_event);
    let mut sync = sync_agents(store, herdr, config, &boards)?;
    let recorded = store.agent_changes_after(*last_event)?;
    if let Some(newest) = recorded.last() {
        *last_event = newest.event_id;
    }
    let boards = boards
        .into_iter()
        .zip(std::mem::take(&mut sync.boards))
        .map(|(board, changes)| BoardPoll {
            recorded: recorded
                .iter()
                .filter(|change| change.board_id == board.id)
                .cloned()
                .collect(),
            board,
            changes,
        })
        .collect();
    Ok((sync, boards))
}

/// One board's share of a watch poll: sync, report, then the Facilitator.
fn watch_board(
    store: &mut Store,
    poll: BoardPoll,
    target: &Target,
    args: &SyncArgs,
    config: &Config,
    sync: &AgentSync,
) -> anyhow::Result<()> {
    let board = &poll.board;
    let label = target.label(board);
    let mut changes = poll.changes?;
    changes.items = poll.recorded;
    let outcome = finish_sync(store, board, config, changes, &sync.updates)?;
    let changes = &outcome.changes;
    for warning in &outcome.warnings {
        eprintln!("warning: {}{warning}", prefix(label));
    }
    print_notices(&outcome.review_notices, label, args.json);
    if let Some(timebox) = &outcome.timebox
        && timebox_reminder_due(store, board, timebox)?
    {
        eprintln!("warning: {}{}", prefix(label), timebox.message());
    }
    if !outcome.is_joined
        && let Err(error) = auto_backup(store, board, &config.backup)
    {
        eprintln!("backup: {}{error}", prefix(label));
    }
    if args.capture {
        capture_changed(store, board, &changes.items);
    }
    if args.json {
        // NDJSON: one array per change-bearing poll, quiet when idle.
        if !changes.items.is_empty() {
            println!(
                "{}",
                serde_json::to_string(&json_lines(&changes.items, label))?
            );
        }
        for line in round_lines(changes) {
            eprintln!("{}{line}", prefix(label));
        }
    } else {
        print_changes(changes, label);
    }
    if outcome.is_joined {
        return Ok(());
    }
    run_facilitator(store, board, config, &sync.agents, args.json)
}

/// The last step of every sync, if the board has the Facilitator on. It only
/// runs after a successful sync, so it never escalates from item states Herdr
/// has already moved past.
fn run_facilitator(
    store: &mut Store,
    board: &Board,
    config: &Config,
    agents: &[Agent],
    json: bool,
) -> anyhow::Result<()> {
    let settings = config.facilitator_for(&board.slug);
    if !settings.enabled {
        return Ok(());
    }
    let notices = facilitate(
        store,
        board,
        &settings,
        config,
        Timestamp::now(),
        &TimeZone::system(),
        agents,
    )
    .context("facilitator")?;
    for notice in &notices {
        let line = format!(
            "[{}] {}: {}",
            notice.board,
            notice.kind.label(),
            notice.body.replace('\n', " · ")
        );
        if json {
            eprintln!("{line}");
        } else {
            println!("{line}");
        }
        if let Err(error) = notify(
            &config.notifications,
            &notification_title(Some(&notice.board)),
            &notice.shown,
        ) {
            eprintln!("notification: {error}");
        }
    }
    Ok(())
}

/// A sync change for JSON output; `board` is only set with `--all-boards`.
#[derive(Serialize)]
struct JsonChange<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    board: Option<&'a str>,
    #[serde(flatten)]
    change: &'a AgentSyncChange,
}

fn json_lines<'a>(changes: &'a [AgentSyncChange], board: Option<&'a str>) -> Vec<JsonChange<'a>> {
    changes
        .iter()
        .map(|change| JsonChange { board, change })
        .collect()
}

/// Lines of agent output captured per changed item by `sync --capture`.
const CAPTURE_LINES: u32 = 40;

fn capture_changed(store: &mut Store, board: &Board, changes: &[AgentSyncChange]) {
    if changes.is_empty() {
        return;
    }
    let herdr = Herdr::new();
    // The output of an agent at another Machine cannot be read here, and that of a Reviewer or
    // Finalizer is not about the work.
    let is_developer = |role: Option<AgentRole>| matches!(role, None | Some(AgentRole::Developer));
    let changes = changes.iter().filter(|change| change.machine.is_none());
    for change in changes.filter(|change| is_developer(change.waiting)) {
        let Ok(Some(item)) = store.get_item(board.id, &change.key) else {
            continue;
        };
        let Some(agent) = item.agent_name.as_deref() else {
            continue;
        };
        // What another session has recorded, whose agent cannot be read here.
        if !store.is_in_this_session(item.id).unwrap_or(false) {
            continue;
        }
        match herdr.agent_read(agent, CAPTURE_LINES) {
            Ok(output) => {
                let output = truncate_output(&output);
                if output.is_empty() {
                    continue;
                }
                if let Err(error) = store.record_item_event(
                    board.id,
                    &change.key,
                    EventKind::AgentOutput,
                    Some(&output),
                ) {
                    eprintln!("capture {}: {error}", change.key);
                }
            }
            Err(error) => eprintln!("capture {}: {error}", change.key),
        }
    }
}

pub(super) fn print_changes(changes: &AgentChanges, label: Option<&str>) {
    let prefix = prefix(label);
    for change in &changes.items {
        let machine = change.machine.as_ref().map(|it| format!(" on {it}"));
        println!(
            "{prefix}{}: {} -> {} ({} {}{}){}",
            change.key,
            change.from.label(),
            change.to.label(),
            match change.waiting {
                None | Some(AgentRole::Developer) => "agent",
                Some(role) => role.as_str(),
            },
            change.agent_status,
            machine.unwrap_or_default(),
            no_report_suffix(change)
        );
    }
    for line in round_lines(changes) {
        println!("{prefix}{line}");
    }
}

/// JSON output only has the status changes, so these go to stderr then.
pub(super) fn print_notices(notices: &[Notice], label: Option<&str>, json: bool) {
    let prefix = prefix(label);
    for notice in notices {
        if json {
            eprintln!("{prefix}{}", notice.command_text());
        } else {
            println!("{prefix}{}", notice.command_text());
        }
    }
}

/// The sync only moves an item to Review when its agent stopped without a
/// Completion Report; a reader must not take that for finished work.
fn no_report_suffix(change: &AgentSyncChange) -> &'static str {
    if change.to == Status::Review && change.waiting.is_none() {
        " · no Completion Report"
    } else {
        ""
    }
}

/// What became of the reviews and merges whose agents have exited or stopped.
fn round_lines(changes: &AgentChanges) -> impl Iterator<Item = String> {
    let reviews = changes
        .aborted_reviews
        .iter()
        .map(|key| format!("{key}: review aborted (reviewer exited)"));
    let finalizes = changes
        .aborted_finalizes
        .iter()
        .map(|key| format!("{key}: finalize aborted (finalizer exited)"));
    reviews.chain(finalizes).chain(changes.stopped_finalizers())
}

fn parse_interval(value: &str) -> anyhow::Result<Duration> {
    let value = value.trim();
    if value.is_empty() {
        return Err(anyhow!("interval must not be empty"));
    }

    let (number, millis_per_unit) = if let Some(rest) = value.strip_suffix("ms") {
        (rest, 1u64)
    } else if let Some(rest) = value.strip_suffix('s') {
        (rest, 1_000)
    } else if let Some(rest) = value.strip_suffix('m') {
        (rest, 60_000)
    } else if let Some(rest) = value.strip_suffix('h') {
        (rest, 3_600_000)
    } else {
        (value, 1_000)
    };

    let number: u64 = number
        .trim()
        .parse()
        .map_err(|_| anyhow!("invalid interval `{value}`; use 1s, 10s, 1m or 1h"))?;
    let millis = number.saturating_mul(millis_per_unit);
    if millis < MIN_INTERVAL.as_millis() as u64 {
        return Err(anyhow!("interval must be at least 1s"));
    }

    Ok(Duration::from_millis(millis).min(MAX_INTERVAL))
}

fn format_interval(interval: Duration) -> String {
    if interval.subsec_millis() == 0 {
        format!("{}s", interval.as_secs())
    } else {
        format!("{}ms", interval.as_millis())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::TEST_HERDR_BIN;
    use crate::domain::{AgentStatus, ItemKind, NewItem};
    use crate::test_fake::write_fake;

    /// Have an agent stop at an approval, and end its link, so that a poll finds nothing
    /// to change itself.
    fn agent_blocks(store: &mut Store, board: &Board) -> String {
        let new = NewItem {
            kind: ItemKind::Task,
            title: "work".to_string(),
            description: None,
            acceptance: None,
            priority: 3,
            points: None,
            difficulty: None,
            labels: Vec::new(),
            external_ref: None,
            workspace_id: None,
            pane_id: None,
            tab_id: None,
            agent_name: None,
            due_on: None,
            estimate_minutes: None,
            spent_minutes: None,
            goal_item: false,
            machine: None,
        };
        let key = store.create_item(board.id, &new, None).expect("item").key;
        store
            .move_item(board.id, &key, Status::Ready)
            .expect("ready");
        store
            .start_item_link(board.id, &key, "w9", "w9:p1", None, "agent")
            .expect("start");
        let blocked = AgentStateUpdate {
            pane_id: Some("w9:p1".to_string()),
            agent_name: None,
            status: AgentStatus::Blocked,
        };
        let changes = store.apply_agent_states(board.id, &[blocked]);
        assert_eq!(changes.expect("sync").len(), 1);
        store.unlink_item(board.id, &key).expect("unlink");
        key
    }

    #[test]
    fn a_watcher_goes_on_reporting_after_a_board_is_deleted() {
        let temp = tempfile::tempdir().expect("tempdir");
        let script = temp.path().join("herdr");
        write_fake(&script, "#!/bin/sh\necho '{\"result\":{\"agents\":[]}}'\n");
        TEST_HERDR_BIN.set(script.to_string_lossy().into_owned());
        let mut store = Store::open_in_memory().expect("store");
        let watched = store.get_or_create_board("watched", "Watched", None);
        let watched = watched.expect("board");
        let deleted = store.get_or_create_board("deleted", "Deleted", None);
        let deleted = deleted.expect("board");
        for _ in 0..3 {
            agent_blocks(&mut store, &deleted);
        }
        let target = Target::Board(Box::new(watched.clone()));
        let herdr = Herdr::new();
        let mut last_event = store.last_event_id().expect("events");
        let version = store.data_version().expect("version");
        assert!(store.delete_board(&deleted, version).expect("delete"));
        poll(
            &mut store,
            &herdr,
            &Config::default(),
            &target,
            &mut last_event,
        )
        .expect("poll");

        let key = agent_blocks(&mut store, &watched);

        let (_, boards) = poll(
            &mut store,
            &herdr,
            &Config::default(),
            &target,
            &mut last_event,
        )
        .expect("poll");
        let recorded: Vec<_> = boards[0].recorded.iter().map(|it| &it.key).collect();
        assert_eq!(recorded, [&key]);
    }

    #[test]
    fn parses_seconds_milliseconds_minutes_and_hours() {
        assert_eq!(parse_interval("10s").expect("10s"), Duration::from_secs(10));
        assert_eq!(
            parse_interval("1000ms").expect("1000ms"),
            Duration::from_secs(1),
            "the minimum is one second"
        );
        assert_eq!(parse_interval("2m").expect("2m"), Duration::from_secs(120));
        assert_eq!(
            parse_interval("2h").expect("2h"),
            Duration::from_secs(3600),
            "clamped to the maximum"
        );
        assert_eq!(
            parse_interval("5").expect("bare seconds"),
            Duration::from_secs(5)
        );
    }

    #[test]
    fn rejects_intervals_below_one_second() {
        for value in ["500ms", "999ms"] {
            let error = parse_interval(value).expect_err(value).to_string();
            assert!(error.contains("at least 1s"), "{value}: {error}");
            assert!(!error.contains("500ms"), "{value}: {error}");
        }
        let error = parse_interval("soon").expect_err("soon").to_string();
        assert!(error.contains("1s"), "{error}");
        assert!(!error.contains("500ms"), "{error}");
    }

    #[test]
    fn rejects_invalid_or_zero_intervals() {
        assert!(parse_interval("0").is_err());
        assert!(parse_interval("0s").is_err());
        assert!(parse_interval("soon").is_err());
        assert!(parse_interval("").is_err());
    }

    #[test]
    fn formats_whole_seconds_without_decimals() {
        assert_eq!(format_interval(Duration::from_secs(10)), "10s");
        assert_eq!(format_interval(Duration::from_millis(1500)), "1500ms");
    }
}
