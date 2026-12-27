use std::process::Command;

use crate::config::NotificationsConfig;
use crate::domain::{Board, Item, Status};
use crate::store::AgentSyncChange;

/// Notify the user about a change `sync` made that is worth interrupting for.
///
/// Only Review and Blocked transitions are announced; working/done bookkeeping
/// stays silent. Notification failures are reported but never block syncing.
///
/// `board` names the board in the title; `sync --all-boards` passes it so a
/// notification says which board it is about.
pub fn notify_change(
    config: &NotificationsConfig,
    change: &AgentSyncChange,
    board: Option<&str>,
) -> Result<(), String> {
    if !matches!(change.to, Status::Review | Status::Blocked) {
        return Ok(());
    }

    let body = move_body(&change.key, change.from, change.to) + no_report_suffix(change);
    notify(config, &notification_title(board), &body)
}

/// Notify the user that an item's own agent moved it, by reporting completion
/// or a block. `sync` only announces the moves it makes itself.
///
/// `caller_pane` is the Herdr pane the command runs in. A user who moves an
/// item knows about it, so only a call from the item's own pane counts.
pub fn notify_agent_move(
    config: &NotificationsConfig,
    board: &Board,
    before: &Item,
    after: &Item,
    caller_pane: Option<&str>,
) -> Result<(), String> {
    let by_its_agent = caller_pane.is_some() && caller_pane == before.pane_id.as_deref();
    if !config.enabled || !by_its_agent || before.status == after.status {
        return Ok(());
    }
    notify(
        config,
        &notification_title(Some(&board.slug)),
        &move_body(&after.key, before.status, after.status),
    )
}

fn move_body(key: &str, from: Status, to: Status) -> String {
    format!("{key}: {} -> {}", from.label(), to.label())
}

/// The sync only moves an item to Review when its agent stopped without a
/// Completion Report; a reader must not take that for finished work.
pub fn no_report_suffix(change: &AgentSyncChange) -> &'static str {
    if change.to == Status::Review {
        " · no Completion Report"
    } else {
        ""
    }
}

/// `herdr-scrum`, or `herdr-scrum · <board>`.
pub fn notification_title(board: Option<&str>) -> String {
    match board {
        Some(board) => format!("herdr-scrum · {board}"),
        None => "herdr-scrum".to_string(),
    }
}

/// Send one desktop notification through `[notifications] command` or the
/// platform default.
pub fn notify(config: &NotificationsConfig, title: &str, body: &str) -> Result<(), String> {
    match &config.command {
        Some(program) => run_notifier(program, &[title, body]),
        None => platform_notify(title, body),
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn run_notifier(program: &str, args: &[&str]) -> Result<(), String> {
    let output = Command::new(program)
        .args(args)
        .output()
        .map_err(|error| format!("run {program}: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        Err(format!(
            "{program} exited with {}: {}",
            output.status,
            stderr.trim()
        ))
    }
}

#[cfg(target_os = "macos")]
fn platform_notify(title: &str, body: &str) -> Result<(), String> {
    let script = format!(
        "display notification \"{}\" with title \"{}\"",
        escape_applescript(body),
        escape_applescript(title)
    );
    run_notifier("osascript", &["-e", &script])
}

#[cfg(target_os = "macos")]
fn escape_applescript(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(target_os = "linux")]
fn platform_notify(title: &str, body: &str) -> Result<(), String> {
    run_notifier("notify-send", &[title, body])
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn platform_notify(_title: &str, _body: &str) -> Result<(), String> {
    Err(
        "desktop notifications are not supported on this platform; set notifications.command"
            .to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    fn change(to: Status) -> AgentSyncChange {
        AgentSyncChange {
            board_id: 1,
            event_id: 1,
            key: "S-1".to_string(),
            from: Status::InProgress,
            to,
            agent_status: "done".to_string(),
        }
    }

    fn script(dir: &Path, body: &str) -> String {
        let path = dir.join("notify");
        fs::write(&path, body).expect("write script");
        let mut permissions = fs::metadata(&path).expect("stat").permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&path, permissions).expect("chmod");
        path.to_string_lossy().into_owned()
    }

    #[test]
    fn review_and_blocked_are_announced() {
        let temp = tempfile::tempdir().expect("tempdir");
        let log = temp.path().join("calls");
        let command = script(
            temp.path(),
            &format!(
                "#!/bin/sh\nprintf '%s|%s\\n' \"$1\" \"$2\" >> '{}'\n",
                log.display()
            ),
        );
        let config = NotificationsConfig {
            enabled: true,
            command: Some(command),
        };

        notify_change(&config, &change(Status::Review), None).expect("review notification");
        notify_change(&config, &change(Status::Blocked), None).expect("blocked notification");

        let calls = fs::read_to_string(&log).expect("read log");
        assert_eq!(
            calls,
            "herdr-scrum|S-1: In Progress -> Review · no Completion Report\nherdr-scrum|S-1: In Progress -> Blocked\n"
        );
    }

    #[test]
    fn other_transitions_are_silent() {
        let temp = tempfile::tempdir().expect("tempdir");
        let log = temp.path().join("calls");
        let command = script(
            temp.path(),
            &format!("#!/bin/sh\ntouch '{}'\n", log.display()),
        );
        let config = NotificationsConfig {
            enabled: true,
            command: Some(command),
        };

        notify_change(&config, &change(Status::InProgress), None).expect("silent");
        assert!(!log.exists());
    }

    #[test]
    fn a_failing_command_is_reported() {
        let temp = tempfile::tempdir().expect("tempdir");
        let command = script(temp.path(), "#!/bin/sh\necho boom >&2\nexit 3\n");
        let config = NotificationsConfig {
            enabled: true,
            command: Some(command),
        };

        let error = notify_change(&config, &change(Status::Review), None).expect_err("must fail");
        assert!(error.contains("exited with"), "error: {error}");
        assert!(error.contains("boom"), "error: {error}");
    }
}
