//! The Background Timer as a launchd agent of the user (macOS).

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};

use super::{Job, call};
use crate::config;
use crate::process;

/// launchd kills a job that ignores the request to end after 20 seconds.
const UNLOAD_TIMEOUT: Duration = Duration::from_secs(25);

pub(super) fn path(name: &str) -> PathBuf {
    config::home_dir().join(format!("Library/LaunchAgents/{name}.plist"))
}

/// `AbandonProcessGroup` lets a notifier outlive the run that called it.
pub(super) fn plist(name: &str, job: &Job) -> String {
    let env: String = job
        .env
        .iter()
        .map(|(name, value)| {
            format!(
                "    <key>{name}</key>\n    <string>{}</string>\n",
                escape(value)
            )
        })
        .collect();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{name}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{program}</string>
    <string>watch</string>
    <string>run</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>
{env}  </dict>
  <key>StartInterval</key>
  <integer>60</integer>
  <key>RunAtLoad</key>
  <true/>
  <key>AbandonProcessGroup</key>
  <true/>
  <key>StandardOutPath</key>
  <string>{log}</string>
  <key>StandardErrorPath</key>
  <string>{log}</string>
</dict>
</plist>
"#,
        program = escape(&job.program.to_string_lossy()),
        log = escape(&job.log.to_string_lossy()),
    )
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub(super) fn load(name: &str) -> anyhow::Result<()> {
    let path = path(name);
    call(
        "launchctl",
        &["bootstrap", &domain()?, &path.to_string_lossy()],
    )
}

pub(super) fn unload(name: &str) -> anyhow::Result<()> {
    if !is_loaded(name) {
        return Ok(());
    }
    let service = format!("{}/{name}", domain()?);
    // It can report that it is still busy, so what counts is the outcome. Until
    // the job is gone, launchd refuses to load it again.
    let result = call("launchctl", &["bootout", &service]);
    let started = Instant::now();
    while is_loaded(name) {
        if started.elapsed() > UNLOAD_TIMEOUT {
            return result.and_then(|()| bail!("launchd did not unload {service}"));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

pub(super) fn is_loaded(name: &str) -> bool {
    domain().is_ok_and(|domain| {
        process::status(
            Command::new("launchctl")
                .args(["print", &format!("{domain}/{name}")])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null()),
        )
        .is_ok_and(|status| status.success())
    })
}

/// Agents that can show notifications live in the domain of the login session.
fn domain() -> anyhow::Result<String> {
    let output = process::output(Command::new("id").arg("-u")).context("run id")?;
    let uid = String::from_utf8_lossy(&output.stdout);
    Ok(format!("gui/{}", uid.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_cannot_break_the_plist() {
        let job = Job {
            program: "/Users/a & b/<x>/herdr-scrum".into(),
            env: vec![("PATH", "/usr/bin:/a&b".to_string())],
            log: "/tmp/output.log".into(),
        };
        let plist = plist("scrum.watch", &job);
        for expected in [
            "<string>scrum.watch</string>",
            "<string>/Users/a &amp; b/&lt;x&gt;/herdr-scrum</string>\n    <string>watch</string>",
            "<key>PATH</key>\n    <string>/usr/bin:/a&amp;b</string>",
        ] {
            assert!(plist.contains(expected), "no {expected} in {plist}");
        }
    }
}
