//! The Background Timer as a systemd timer of the user, and the Live Connection as a service
//! (Linux).

use std::path::PathBuf;
use std::process::{Command, Stdio};

use super::{Job, RESTART_SECS, Task, call};
use crate::config;
use crate::process;

const DESCRIPTION: &str = "herdr-scrum: sync all boards and run the Facilitator";
const OF_THE_CONNECTION: &str = "herdr-scrum: stay connected to the hub";

pub(super) fn path(name: &str, kind: &str) -> PathBuf {
    config::xdg_config_home().join(format!("systemd/user/{name}.{kind}"))
}

/// systemd would otherwise move runs by up to a minute to save power.
pub(super) fn timer() -> String {
    format!(
        "[Unit]\n\
         Description={DESCRIPTION}\n\
         \n\
         [Timer]\n\
         OnCalendar=minutely\n\
         AccuracySec=1s\n\
         \n\
         [Install]\n\
         WantedBy=timers.target\n"
    )
}

/// `KillMode=process` lets a notifier outlive the run that called it, and also what
/// [`start_detached`](crate::process::start_detached) starts. That has a session of its own, but
/// systemd goes by the unit that a process comes from.
pub(super) fn service(job: &Job) -> String {
    let env: String = job
        .env
        .iter()
        .map(|(name, value)| format!("Environment={}\n", quote(&format!("{name}={value}"))))
        .collect();
    let program = quote(&job.program.to_string_lossy());
    let [command, subcommand] = job.task.args();
    match job.task {
        Task::Timer => format!(
            "[Unit]\n\
             Description={DESCRIPTION}\n\
             \n\
             [Service]\n\
             Type=oneshot\n\
             KillMode=process\n\
             ExecStart={program} {command} {subcommand}\n\
             {env}"
        ),
        // Without `StartLimitIntervalSec=0`, systemd gives up after some restarts.
        Task::Connection => format!(
            "[Unit]\n\
             Description={OF_THE_CONNECTION}\n\
             StartLimitIntervalSec=0\n\
             \n\
             [Service]\n\
             Restart=always\n\
             RestartSec={RESTART_SECS}\n\
             KillMode=process\n\
             ExecStart={program} {command} {subcommand}\n\
             {env}\n\
             [Install]\n\
             WantedBy=default.target\n"
        ),
    }
}

fn quote(text: &str) -> String {
    let text = text
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    format!("\"{text}\"")
}

/// The unit that is enabled.
fn enabled(task: Task, name: &str) -> String {
    match task {
        Task::Timer => format!("{name}.timer"),
        Task::Connection => format!("{name}.service"),
    }
}

pub(super) fn load(task: Task, name: &str) -> anyhow::Result<()> {
    reload()?;
    systemctl(&["enable", "--now", &enabled(task, name)])
}

pub(super) fn unload(task: Task, name: &str) -> anyhow::Result<()> {
    let is_installed = match task {
        Task::Timer => path(name, "timer").exists(),
        Task::Connection => path(name, "service").exists(),
    };
    if !is_installed {
        return Ok(());
    }
    systemctl(&["disable", "--now", &enabled(task, name)])?;
    match task {
        Task::Timer => systemctl(&["stop", &format!("{name}.service")]),
        Task::Connection => Ok(()),
    }
}

pub(super) fn reload() -> anyhow::Result<()> {
    systemctl(&["daemon-reload"])
}

pub(super) fn is_loaded(task: Task, name: &str) -> bool {
    // A service that waits to be started again is not active.
    let question = match task {
        Task::Timer => "is-active",
        Task::Connection => "is-enabled",
    };
    process::status(
        Command::new("systemctl")
            .args(["--user", question, "--quiet", &enabled(task, name)])
            .stdin(Stdio::null())
            .stderr(Stdio::null()),
    )
    .is_ok_and(|status| status.success())
}

fn systemctl(args: &[&str]) -> anyhow::Result<()> {
    call("systemctl", &[&["--user"], args].concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(task: Task) -> Job {
        Job {
            task,
            program: r#"/home/a "b" 100%/herdr-scrum"#.into(),
            env: vec![("PATH", r"/usr/bin:/a\b c".to_string())],
            log: "/tmp/output.log".into(),
        }
    }

    #[test]
    fn values_cannot_break_the_unit() {
        for (task, command) in [(Task::Timer, "watch run"), (Task::Connection, "hub run")] {
            let service = service(&job(task));
            for expected in [
                &format!(r#"ExecStart="/home/a \"b\" 100%%/herdr-scrum" {command}"#),
                r#"Environment="PATH=/usr/bin:/a\\b c""#,
            ] {
                assert!(service.contains(expected), "no {expected} in {service}");
            }
        }
    }

    #[test]
    fn the_connection_is_always_started_again() {
        let service = service(&job(Task::Connection));
        for expected in [
            "[Unit]\nDescription=herdr-scrum: stay connected to the hub\nStartLimitIntervalSec=0\n",
            "\n[Service]\nRestart=always\nRestartSec=10\n",
            "\n\n[Install]\nWantedBy=default.target\n",
        ] {
            assert!(service.contains(expected), "no {expected} in {service}");
        }
    }
}
