//! `watch`: installing, removing and showing the Background Timer, and what that runs every minute.

use anyhow::{Context, bail};
use jiff::{Timestamp, ZonedDateTime};

use super::sync::sync_all_once;
use crate::cli::{WatchArgs, WatchCommand};
use crate::config::{self, Config};
pub(super) use crate::domain::facilitator::format_age as ago;
use crate::herdr::HerdrError;
use crate::service::live_connection::{self, LiveState};
use crate::service::watch::{BackgroundTimer, ConnectionStatus, LastRun, RunResult, TimerStatus};
use crate::store::Store;

pub fn run(args: WatchArgs) -> anyhow::Result<()> {
    let timer = BackgroundTimer::new();
    match args.command {
        WatchCommand::Install => install(&timer),
        WatchCommand::Uninstall => uninstall(&timer),
        WatchCommand::Status(args) if args.json => {
            println!("{}", serde_json::to_string_pretty(&timer.status())?);
            Ok(())
        }
        WatchCommand::Status(_) => {
            print_status(&timer.status());
            Ok(())
        }
        WatchCommand::Run => run_once(&timer),
    }
}

fn install(timer: &BackgroundTimer) -> anyhow::Result<()> {
    // Every run would fail with what is wrong here, and nobody would see it.
    let config = Config::try_load()?;
    // Also keeps a debug build from replacing the timer of the live board.
    Store::open_default().context("open scrum database")?;
    timer.install().context(
        "the background timer is not installed; \
         `herdr-scrum sync --watch --all-boards` does the same while it runs",
    )?;

    let status = timer.status();
    println!(
        "installed the background timer: every minute {} syncs all boards and runs the Facilitator",
        status.scheduler
    );
    print_details(&status);
    print_installed_connection(&status);
    if !config.facilitator_in_use() {
        println!(
            "the Facilitator is off; to get escalations and reminders, set `[facilitator] \
             enabled = true` in {}",
            config::plugin_config_dir().join("config.toml").display()
        );
    }
    Ok(())
}

fn uninstall(timer: &BackgroundTimer) -> anyhow::Result<()> {
    if cfg!(debug_assertions) && !config::state_dir_is_set() {
        bail!("a debug build does not remove the background timer of the live board");
    }
    let has_connection = timer
        .connection_status()
        .is_some_and(|connection| connection.installed);
    if timer.uninstall()? {
        let both = if has_connection {
            " and the live connection"
        } else {
            ""
        };
        println!("removed the background timer{both}");
    } else {
        println!("the background timer is not installed");
    }
    Ok(())
}

fn print_status(status: &TimerStatus) {
    println!("background timer: {}", describe(status));
    if status.installed {
        print_details(status);
    }
    let hub_error = status
        .last_run
        .as_ref()
        .and_then(|run| run.hub_error.as_ref());
    if let Some(error) = hub_error {
        println!("  hub:  WARNING {error}");
    }
    if let Some(connection) = &status.live_connection {
        println!(
            "live connection: {}",
            describe_connection(status.scheduler, connection)
        );
        if connection.installed {
            print_connection_details(connection);
        }
    }
}

/// Say that the Live Connection was installed, also for `hub connect`.
pub(super) fn print_installed_connection(status: &TimerStatus) {
    if let Some(connection) = &status.live_connection {
        println!(
            "installed the live connection: {} keeps this computer connected to the hub, so that \
             changes arrive within seconds",
            status.scheduler
        );
        print_connection_details(connection);
    }
}

fn print_connection_details(connection: &ConnectionStatus) {
    println!("  unit: {}", connection.unit.display());
    println!("  log:  {}", connection.log);
}

/// One line, also for `doctor`.
pub(super) fn describe_connection(scheduler: &str, connection: &ConnectionStatus) -> String {
    if !connection.installed {
        return "not installed (`herdr-scrum watch install`)".to_string();
    }
    if let Some(problem) = &connection.problem {
        return format!("WARNING {problem}");
    }
    let lasted = connection.live.since.map(|since| {
        let lasted = Timestamp::now().duration_since(since);
        format!(" for {}", ago(lasted))
    });
    let lasted = lasted.unwrap_or_default();
    let state = match connection.live.state {
        LiveState::Off => "not running yet".to_string(),
        LiveState::Connected => format!("connected{lasted}"),
        LiveState::Disconnected => format!("not connected{lasted}; see `herdr-scrum hub status`"),
    };
    format!("on ({scheduler}; {state})")
}

fn print_details(status: &TimerStatus) {
    if let Some(program) = &status.program {
        println!("  runs: {}", program.display());
    }
    println!("  unit: {}", status.unit.display());
    println!("  log:  {}", status.log);
}

/// One line, also for `doctor`.
pub(super) fn describe(status: &TimerStatus) -> String {
    if !status.installed {
        return "not installed (`herdr-scrum watch install`)".to_string();
    }
    if let Some(problem) = &status.problem {
        return format!("WARNING {problem}");
    }
    let last_run = match &status.last_run {
        None => "has not run yet".to_string(),
        Some(run) => {
            let result = match run.result {
                RunResult::HerdrNotRunning => ", but Herdr was not running",
                RunResult::Ok | RunResult::Failed => "",
            };
            format!("last run {} ago{result}", run.age().map_or("?".into(), ago))
        }
    };
    format!("on ({}, every minute; {last_run})", status.scheduler)
}

/// What the timer runs. Nobody watches, so it only prints what is new, and
/// leaves the result for `watch status` and `doctor`.
fn run_once(timer: &BackgroundTimer) -> anyhow::Result<()> {
    timer.rotate_logs();
    let log_size = timer.log_size();

    let result = sync_once();
    let mut run = match &result {
        Ok(()) => LastRun::now(RunResult::Ok, None),
        Err(error) if herdr_is_not_running(error) => LastRun::now(RunResult::HerdrNotRunning, None),
        Err(error) => LastRun::now(RunResult::Failed, Some(format!("{error:#}"))),
    };
    // Last, so that a hub that does not answer holds up no board.
    run.hub_error = check_in().err().map(|error| format!("{error:#}"));
    let last = timer.last_run();
    let (known, known_hub) = last.map_or((None, None), |last| (last.error, last.hub_error));
    timer.record(&run).context("record the run")?;
    for (what, error, known) in [
        ("sync", &run.error, known),
        ("hub", &run.hub_error, known_hub),
    ] {
        if let Some(error) = error
            && known.as_ref() != Some(error)
        {
            eprintln!("{what}: {error}");
        }
    }
    // The lines that a sync prints do not say when. The journal does, but the
    // log file of launchd does not.
    if timer.log_size() > log_size {
        println!("-- {}", ZonedDateTime::now().strftime("%Y-%m-%d %H:%M:%S"));
    }
    if run.result == RunResult::Failed {
        std::process::exit(1);
    }
    Ok(())
}

fn sync_once() -> anyhow::Result<()> {
    let config = Config::try_load().map_err(|error| {
        anyhow::anyhow!(
            "{error}; dispatch, queued starts and Base Branch reporting are paused until \
             config.toml is corrected"
        )
    })?;
    let mut store = Store::open_default().context("open scrum database")?;
    sync_all_once(&mut store, &config)
}

/// Also without Herdr, and whatever a sync has to say: this computer is there.
fn check_in() -> anyhow::Result<()> {
    let config = Config::try_load().ok();
    let Ok(mut store) = Store::open_default_for_reading() else {
        // The sync has said so, and without the database nobody knows of a connection.
        return Ok(());
    };
    live_connection::check_in_unless_done(&mut store, config.as_ref())
}

fn herdr_is_not_running(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<HerdrError>()
        .is_some_and(HerdrError::is_not_running)
}
