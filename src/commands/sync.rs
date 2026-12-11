use std::time::Duration;

use anyhow::{Context, anyhow};
use jiff::ZonedDateTime;

use crate::cli::SyncArgs;
use crate::commands::context::{Ctx, resolve_board};
use crate::config::{Config, NotificationsConfig};
use crate::domain::{Board, EventKind, Status};
use crate::herdr::Herdr;
use crate::service::flow::{TimeboxOutcome, enforce_timebox};
use crate::service::{
    auto_backup, cleanup_finished_rounds, clear_item_badges, notify_change, refresh_board_badges,
    release_managed_tab, truncate_output, uncommitted_review_warning,
};
use crate::store::{AgentStateUpdate, AgentSyncChange, Store};

const DEFAULT_INTERVAL: Duration = Duration::from_secs(10);
const MIN_INTERVAL: Duration = Duration::from_secs(1);
const MAX_INTERVAL: Duration = Duration::from_secs(3600);
/// How often `sync --watch` repeats the overdue-sprint reminder.
const TIMEBOX_REMINDER_EVERY: Duration = Duration::from_secs(3600);

pub fn run(args: SyncArgs, ctx: Ctx<'_>) -> anyhow::Result<()> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, ctx)?.board;
    let config = ctx.config;
    let interval = match args.interval.as_deref() {
        Some(value) => parse_interval(value)?,
        None => DEFAULT_INTERVAL,
    };

    if args.watch {
        return watch(&mut store, &board, &args, config, interval);
    }

    let outcome = sync_once(&mut store, &board, config)?;
    for warning in &outcome.warnings {
        eprintln!("warning: {warning}");
    }
    if let Some(timebox) = &outcome.timebox {
        eprintln!("warning: {}", timebox.message());
    }
    if let Err(error) = auto_backup(&store, &board, &config.backup) {
        eprintln!("backup: {error}");
    }
    if args.notify || config.notifications.enabled {
        send_notifications(&config.notifications, &outcome.changes);
    }
    if args.capture {
        capture_changed(&mut store, &board, &outcome.changes);
    }

    if args.json {
        println!("{}", serde_json::to_string_pretty(&outcome.changes)?);
        return Ok(());
    }

    print_changes(&outcome, true);
    Ok(())
}

struct SyncOutcome {
    changes: Vec<AgentSyncChange>,
    badged: usize,
    /// Items whose reviewer disappeared without a verdict.
    aborted_reviews: Vec<String>,
    /// Items whose finalizer disappeared before finishing.
    aborted_finalizes: Vec<String>,
    /// Non-fatal notices, for example uncommitted worktree changes entering Review.
    warnings: Vec<String>,
    /// The active sprint ran past its timebox (or was auto-closed).
    timebox: Option<TimeboxOutcome>,
}

fn sync_once(store: &mut Store, board: &Board, config: &Config) -> anyhow::Result<SyncOutcome> {
    let herdr = Herdr::new();
    let agents = herdr.agents().context("read herdr agents")?;

    let updates = agents
        .agents
        .iter()
        .map(|agent| AgentStateUpdate {
            pane_id: agent.pane_id.clone(),
            agent_name: agent.name.clone(),
            status: agent.status(),
        })
        .collect::<Vec<_>>();

    let changes = store.apply_agent_states(board.id, &updates)?;
    // Entering Review in worktree mode only merges what was committed; warn
    // (without blocking) when the item's checkout still has uncommitted work.
    let mode = config.workspace_mode();
    let mut warnings = changes
        .iter()
        .filter(|change| change.to == Status::Review)
        .filter_map(|change| store.get_item(board.id, &change.key).ok().flatten())
        .filter_map(|item| uncommitted_review_warning(board, &item, Status::Review, mode))
        .collect::<Vec<_>>();
    // A reviewer that exits without a verdict must not lock the item out of
    // the next review round. This is independent from the implementation link.
    let aborted_reviews = store.abort_stale_reviews(board.id, &updates)?;
    let aborted_finalizes = store.abort_stale_finalizes(board.id, &updates)?;
    // Release tabs of rounds that just reached a terminal state. Done before
    // badge refresh so an emptied shared workspace is not written to again.
    if let Err(error) = cleanup_finished_rounds(store, &herdr, board) {
        warnings.push(format!("round cleanup: {error:#}"));
    }
    // Best effort: a snapshot failure must not break agent syncing. Taken
    // before a timebox auto-close so the last day is recorded.
    let _ = store.snapshot_sprint(board.id);
    let timebox = match enforce_timebox(store, board, config, ZonedDateTime::now().date()) {
        Ok(timebox) => timebox,
        Err(error) => {
            warnings.push(format!("timebox: {error:#}"));
            None
        }
    };
    if let Some(TimeboxOutcome::Closed(summary)) = &timebox {
        for item in &summary.carryover {
            clear_item_badges(&herdr, store, item, config.workspace_mode());
            release_managed_tab(&herdr, store, item, config.workspace_mode());
        }
    }
    let badged = refresh_board_badges(store, board, config.workspace_mode())?;
    Ok(SyncOutcome {
        changes,
        badged,
        aborted_reviews,
        aborted_finalizes,
        warnings,
        timebox,
    })
}

/// Poll forever. A transient Herdr failure is reported and retried instead of
/// killing a watcher the user may have put in a launchd/systemd unit.
///
/// Every poll is its own operation and re-reads the plugin config, so edits
/// (workspace mode, timebox, notifications) apply without restarting the
/// watcher. A config that stops parsing keeps the last good one.
fn watch(
    store: &mut Store,
    board: &Board,
    args: &SyncArgs,
    config: &Config,
    interval: Duration,
) -> anyhow::Result<()> {
    let mut config = config.clone();
    if !args.json {
        println!(
            "watching {} every {} · Ctrl-C to stop",
            board.slug,
            format_interval(interval)
        );
    }

    // An overdue sprint is a standing reminder, not a per-poll message.
    let mut last_timebox_reminder: Option<std::time::Instant> = None;
    let mut first = true;
    loop {
        if !std::mem::take(&mut first) {
            match Config::try_load() {
                Ok(fresh) => config = fresh,
                Err(error) => eprintln!("config: {error}; keeping the previous config"),
            }
        }
        match sync_once(store, board, &config) {
            Ok(outcome) => {
                for warning in &outcome.warnings {
                    eprintln!("warning: {warning}");
                }
                match &outcome.timebox {
                    Some(TimeboxOutcome::Closed(_)) => {
                        eprintln!("warning: {}", outcome.timebox.as_ref().unwrap().message());
                        last_timebox_reminder = None;
                    }
                    Some(overdue) => {
                        let due = last_timebox_reminder
                            .is_none_or(|at| at.elapsed() >= TIMEBOX_REMINDER_EVERY);
                        if due {
                            eprintln!("warning: {}", overdue.message());
                            last_timebox_reminder = Some(std::time::Instant::now());
                        }
                    }
                    None => last_timebox_reminder = None,
                }
                if let Err(error) = auto_backup(store, board, &config.backup) {
                    eprintln!("backup: {error}");
                }
                if args.notify || config.notifications.enabled {
                    send_notifications(&config.notifications, &outcome.changes);
                }
                if args.capture {
                    capture_changed(store, board, &outcome.changes);
                }
                if args.json {
                    // NDJSON: one array per change-bearing poll, quiet when idle.
                    if !outcome.changes.is_empty() {
                        println!("{}", serde_json::to_string(&outcome.changes)?);
                    }
                    for key in &outcome.aborted_reviews {
                        eprintln!("{key}: review aborted (reviewer exited)");
                    }
                    for key in &outcome.aborted_finalizes {
                        eprintln!("{key}: finalize aborted (finalizer exited)");
                    }
                } else if !outcome.changes.is_empty()
                    || !outcome.aborted_reviews.is_empty()
                    || !outcome.aborted_finalizes.is_empty()
                {
                    print_changes(&outcome, false);
                }
            }
            Err(error) => eprintln!("sync: {error}"),
        }
        std::thread::sleep(interval);
    }
}

/// Lines of agent output captured per changed item by `sync --capture`.
const CAPTURE_LINES: u32 = 40;

fn capture_changed(store: &mut Store, board: &Board, changes: &[AgentSyncChange]) {
    if changes.is_empty() {
        return;
    }
    let herdr = Herdr::new();
    for change in changes {
        let Ok(Some(item)) = store.get_item(board.id, &change.key) else {
            continue;
        };
        let Some(agent) = item.agent_name.as_deref() else {
            continue;
        };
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

fn send_notifications(config: &NotificationsConfig, changes: &[AgentSyncChange]) {
    for change in changes {
        if let Err(error) = notify_change(config, change) {
            eprintln!("notification: {error}");
        }
    }
}

fn print_changes(outcome: &SyncOutcome, verbose: bool) {
    if outcome.changes.is_empty() {
        if verbose && outcome.aborted_reviews.is_empty() && outcome.aborted_finalizes.is_empty() {
            println!("no agent-driven status changes");
        }
    } else {
        for change in &outcome.changes {
            println!(
                "{}: {} -> {} (agent {})",
                change.key,
                change.from.label(),
                change.to.label(),
                change.agent_status
            );
        }
    }
    for key in &outcome.aborted_reviews {
        println!("{key}: review aborted (reviewer exited)");
    }
    for key in &outcome.aborted_finalizes {
        println!("{key}: finalize aborted (finalizer exited)");
    }
    if verbose {
        println!("updated badges on {} item(s)", outcome.badged);
    }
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
        .map_err(|_| anyhow!("invalid interval `{value}`; use 500ms, 10s, 1m or 1h"))?;
    if number == 0 {
        return Err(anyhow!("interval must be at least 1s"));
    }

    let millis = number.saturating_mul(millis_per_unit);
    Ok(Duration::from_millis(millis).clamp(MIN_INTERVAL, MAX_INTERVAL))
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

    #[test]
    fn parses_seconds_milliseconds_minutes_and_hours() {
        assert_eq!(parse_interval("10s").expect("10s"), Duration::from_secs(10));
        assert_eq!(
            parse_interval("500ms").expect("500ms"),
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
