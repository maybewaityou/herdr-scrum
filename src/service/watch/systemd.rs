//! The Background Timer as a systemd timer of the user (Linux).

use std::path::PathBuf;
use std::process::{Command, Stdio};

use super::{Job, call};
use crate::config;
use crate::process;

const DESCRIPTION: &str = "herdr-scrum: sync all boards and run the Facilitator";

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

/// `KillMode=process` lets a notifier outlive the run that called it.
pub(super) fn service(job: &Job) -> String {
    let env: String = job
        .env
        .iter()
        .map(|(name, value)| format!("Environment={}\n", quote(&format!("{name}={value}"))))
        .collect();
    format!(
        "[Unit]\n\
         Description={DESCRIPTION}\n\
         \n\
         [Service]\n\
         Type=oneshot\n\
         KillMode=process\n\
         ExecStart={} watch run\n\
         {env}",
        quote(&job.program.to_string_lossy())
    )
}

fn quote(text: &str) -> String {
    let text = text
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    format!("\"{text}\"")
}

pub(super) fn load(name: &str) -> anyhow::Result<()> {
    reload()?;
    systemctl(&["enable", "--now", &format!("{name}.timer")])
}

pub(super) fn unload(name: &str) -> anyhow::Result<()> {
    if !path(name, "timer").exists() {
        return Ok(());
    }
    systemctl(&["disable", "--now", &format!("{name}.timer")])?;
    systemctl(&["stop", &format!("{name}.service")])
}

pub(super) fn reload() -> anyhow::Result<()> {
    systemctl(&["daemon-reload"])
}

pub(super) fn is_loaded(name: &str) -> bool {
    process::status(
        Command::new("systemctl")
            .args(["--user", "is-active", "--quiet", &format!("{name}.timer")])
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

    #[test]
    fn values_cannot_break_the_unit() {
        let job = Job {
            program: r#"/home/a "b" 100%/herdr-scrum"#.into(),
            env: vec![("PATH", r"/usr/bin:/a\b c".to_string())],
            log: "/tmp/output.log".into(),
        };
        let service = service(&job);
        for expected in [
            r#"ExecStart="/home/a \"b\" 100%%/herdr-scrum" watch run"#,
            r#"Environment="PATH=/usr/bin:/a\\b c""#,
        ] {
            assert!(service.contains(expected), "no {expected} in {service}");
        }
    }
}
