use std::process::Command;

use crate::config::NotificationsConfig;
use crate::domain::Status;
use crate::store::AgentSyncChange;

/// Notify the user about an agent-driven change worth interrupting for.
///
/// Only Review and Blocked transitions are announced; working/done bookkeeping
/// stays silent. Notification failures are reported but never block syncing.
pub fn notify_change(config: &NotificationsConfig, change: &AgentSyncChange) -> Result<(), String> {
    if !matches!(change.to, Status::Review | Status::Blocked) {
        return Ok(());
    }

    let title = "herdr-scrum";
    let body = format!(
        "{}: {} -> {}",
        change.key,
        change.from.label(),
        change.to.label()
    );

    match &config.command {
        Some(program) => run_notifier(program, &[title, &body]),
        None => platform_notify(title, &body),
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

        notify_change(&config, &change(Status::Review)).expect("review notification");
        notify_change(&config, &change(Status::Blocked)).expect("blocked notification");

        let calls = fs::read_to_string(&log).expect("read log");
        assert_eq!(
            calls,
            "herdr-scrum|S-1: In Progress -> Review\nherdr-scrum|S-1: In Progress -> Blocked\n"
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

        notify_change(&config, &change(Status::InProgress)).expect("silent");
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

        let error = notify_change(&config, &change(Status::Review)).expect_err("must fail");
        assert!(error.contains("exited with"), "error: {error}");
        assert!(error.contains("boom"), "error: {error}");
    }
}
