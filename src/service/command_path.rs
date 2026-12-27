//! The `PATH` for the commands a user configured.
//!
//! Herdr starts the board and its hooks itself, not through the user's shell. They
//! have the `PATH` of the Herdr server then, without what the startup files of the
//! shell add to it, such as the directories of nvm, bun and Homebrew. A command that
//! works in a terminal would not be found.

use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::process::CommandExt;
use std::sync::OnceLock;
use std::time::Duration;

use super::shell;

/// Herdr sets it for everything it starts from a plugin, but not in its tabs.
pub(super) const PLUGIN_VARIABLE: &str = "HERDR_PLUGIN_ID";

/// How long the shell may take for its startup files.
const LIMIT: Duration = Duration::from_secs(10);

/// Asks the shell, and then ends whatever its startup files have left running.
///
/// It has to be a login shell, as in the tabs of Herdr on macOS, and an interactive
/// one: zsh reads `~/.zshrc`, where nvm usually is, for no other. What these files
/// print goes nowhere, and the answer to a file of its own.
///
/// The shell passes its `PATH` on to `sh`, because fish writes it in another way.
const ASK: &str = r#"
"$SHELL" -i -l -c 'exec /bin/sh -c '\''printf "%s\n" "$PATH" >"$HERDR_SCRUM_PATH_FILE"'\''' >/dev/null 2>&1
kill -KILL 0
"#;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum CommandPath {
    /// The one of this process is right.
    Own,
    /// The one that the user's shell has.
    OfShell(OsString),
    /// The one of this process, although it should be that of the shell. Says why.
    Unknown(String),
}

/// The `PATH` for commands that this process runs. The shell is asked once.
pub(super) fn command_path() -> &'static CommandPath {
    static PATH: OnceLock<CommandPath> = OnceLock::new();
    PATH.get_or_init(|| {
        // Unit tests may run inside Herdr, and must not depend on the shell of
        // whoever runs them.
        if cfg!(test) || !started_by_herdr() {
            return CommandPath::Own;
        }
        let shell = std::env::var_os("SHELL").unwrap_or_default();
        ask(&shell, LIMIT).map_or_else(CommandPath::Unknown, CommandPath::OfShell)
    })
}

/// Whether Herdr started this process, and no terminal is in between, like the one
/// that an editor opened from the board can have.
///
/// A `PATH` from a terminal must stay as it is: it can hold what only counts there,
/// such as the choice of `nvm use` or a virtual environment.
fn started_by_herdr() -> bool {
    std::env::var_os(PLUGIN_VARIABLE).is_some() && !is_job_of_a_shell()
}

/// Whether somebody entered this command in a terminal.
///
/// The shell there gives each command a process group of its own. What Herdr starts
/// in a pane stays in the group of the first process there.
fn is_job_of_a_shell() -> bool {
    let in_terminal = File::open("/dev/tty").is_ok();
    let first = rustix::process::getsid(None);
    in_terminal && first != Ok(rustix::process::getpgrp())
}

/// The `PATH` that `shell` has once it has read its startup files, or why it is not
/// known.
fn ask(shell: &OsStr, limit: Duration) -> Result<OsString, String> {
    if shell.is_empty() {
        return Err("$SHELL is not set".to_string());
    }
    let name = shell.display();
    let answer = shell::temp_file().and_then(|(file, _)| {
        let finished = run_detached(shell, file.as_os_str(), limit);
        let answer = fs::read(&file);
        let _ = fs::remove_file(&file);
        Ok(if finished? { Some(answer?) } else { None })
    });
    match answer {
        Ok(Some(mut path)) => {
            // The line break shows that the answer is complete.
            if path.pop() == Some(b'\n') && !path.is_empty() {
                Ok(OsString::from_vec(path))
            } else {
                Err(format!("{name} ended without telling it"))
            }
        }
        Ok(None) => Err(format!("{name} was not ready after {limit:?}")),
        Err(error) => Err(format!("{name} could not be asked: {error}")),
    }
}

/// Whether `shell` came to its end in time. Nothing is left of it either way.
///
/// An interactive shell takes over the terminal it finds. In a session of its own it
/// finds none, so the board keeps its keys and its screen, and a startup file that
/// asks something gets no answer instead of waiting for one.
fn run_detached(shell: &OsStr, answer: &OsStr, limit: Duration) -> io::Result<bool> {
    let mut command = shell::supervised(ASK);
    command
        .env("SHELL", shell)
        .env("HERDR_SCRUM_PATH_FILE", answer);
    // SAFETY: between fork and exec only async-signal-safe functions may be called.
    // `setsid` is one, and turning its error into an `io::Error` allocates nothing.
    unsafe {
        command.pre_exec(|| Ok(rustix::process::setsid().map(|_| ())?));
    }
    let run = shell::run_supervised(command, limit, &mut io::sink())?;
    Ok(run.status.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::path::{Path, PathBuf};
    use std::time::Instant;

    use crate::process::with_enough_time;
    use crate::test_script::write_script;

    const LONG: Duration = Duration::from_secs(30);

    /// The shells that this machine has.
    fn installed_shells() -> Vec<PathBuf> {
        let path = std::env::var_os("PATH").unwrap_or_default();
        ["bash", "zsh", "fish"]
            .iter()
            .filter_map(|name| {
                std::env::split_paths(&path)
                    .map(|dir| dir.join(name))
                    .find(|file| file.is_file())
            })
            .collect()
    }

    /// `shell` for a user who has `startup` in the file that a login or an
    /// interactive shell reads.
    fn shell_of_user(home: &Path, shell: &Path, startup: &str) -> OsString {
        let file = match shell.file_name().and_then(OsStr::to_str) {
            Some("fish") => ".config/fish/config.fish",
            Some("zsh") => ".zshrc",
            _ => ".bash_profile",
        };
        let file = home.join(file);
        fs::create_dir_all(file.parent().expect("parent")).expect("mkdir");
        fs::write(file, startup).expect("write");
        let program = home.join("shell");
        write_script(
            &program,
            format!(
                "#!/bin/sh\nunset ZDOTDIR XDG_CONFIG_HOME\nexport HOME='{}'\nexec '{}' \"$@\"\n",
                home.display(),
                shell.display()
            ),
        );
        program.into_os_string()
    }

    /// Ask bash, which every machine has.
    fn ask_bash(home: &Path, startup: &str, limit: Duration) -> Result<OsString, String> {
        ask(&shell_of_user(home, Path::new("bash"), startup), limit)
    }

    fn assert_gone(pid_file: &Path) {
        let pid = fs::read_to_string(pid_file).expect("it ran");
        let pid = pid.trim().parse().expect("a pid");
        let pid = rustix::process::Pid::from_raw(pid).expect("a pid");
        // A killed process exists until somebody has asked for its exit status.
        let deadline = Instant::now() + LONG;
        while rustix::process::test_kill_process(pid).is_ok() {
            assert!(Instant::now() < deadline, "it is still running");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn every_shell_tells_its_path() {
        for shell in installed_shells() {
            let home = tempfile::tempdir().expect("tempdir");
            let export = if shell.ends_with("fish") {
                "set -gx PATH \"/my tools\" /second $PATH"
            } else {
                "export PATH=\"/my tools:/second:$PATH\""
            };
            let shell = shell_of_user(home.path(), &shell, export);

            let path = ask(&shell, LONG).expect("a PATH");

            let path = path.into_string().expect("UTF-8");
            assert!(path.starts_with("/my tools:/second:/"), "{shell:?}: {path}");
            assert!(!path.contains('\n'), "{shell:?}: {path}");
        }
    }

    #[test]
    fn startup_files_may_print_ask_and_fail() {
        for shell in installed_shells() {
            let home = tempfile::tempdir().expect("tempdir");
            let export = if shell.ends_with("fish") {
                "set -gx PATH /mine $PATH"
            } else {
                "export PATH=/mine:$PATH"
            };
            let startup = format!(
                "echo PATH=/wrong; echo /wrong >&2\n\
                 read answer; read answer </dev/tty\n\
                 {export}\n\
                 no-such-command; false\n"
            );
            let shell = shell_of_user(home.path(), &shell, &startup);

            let path = ask(&shell, LONG).expect("a PATH");

            let path = path.into_string().expect("UTF-8");
            assert!(path.starts_with("/mine:"), "{shell:?}: {path}");
            assert!(!path.contains("wrong"), "{shell:?}: {path}");
        }
    }

    #[test]
    fn a_shell_that_does_not_come_to_an_end_is_stopped() {
        let startup = "echo $$ >~/pid; sleep 60 & echo $! >~/child; sleep 60";
        let home = with_enough_time(|limit| {
            let home = tempfile::tempdir().expect("tempdir");
            let started = Instant::now();

            let answer = ask_bash(home.path(), startup, limit);

            let why = answer.expect_err("no PATH");
            let expected = format!("/shell was not ready after {limit:?}");
            assert!(why.ends_with(&expected), "{why}");
            assert!(started.elapsed() < limit + LONG, "it waited");
            let child = fs::read_to_string(home.path().join("child"));
            child.is_ok_and(|pid| pid.ends_with('\n')).then_some(home)
        });

        assert_gone(&home.path().join("pid"));
        assert_gone(&home.path().join("child"));
    }

    #[test]
    fn what_a_startup_file_leaves_running_is_stopped() {
        let home = tempfile::tempdir().expect("tempdir");
        let startup = "sleep 60 & echo $! >~/child; export PATH=/mine:$PATH";

        let path = ask_bash(home.path(), startup, LONG).expect("a PATH");

        assert!(path.to_string_lossy().starts_with("/mine:"), "{path:?}");
        assert_gone(&home.path().join("child"));
    }

    #[test]
    fn a_shell_without_an_answer_is_named() {
        let home = tempfile::tempdir().expect("tempdir");
        let why = ask_bash(home.path(), "exit 0", LONG).expect_err("no PATH");
        assert!(why.ends_with("/shell ended without telling it"), "{why}");

        let missing = home.path().join("missing");
        let why = ask(missing.as_os_str(), LONG).expect_err("no shell");
        assert!(why.ends_with("/missing ended without telling it"), "{why}");

        let why = ask(OsStr::new(""), LONG).expect_err("no shell");
        assert_eq!(why, "$SHELL is not set");
    }
}
