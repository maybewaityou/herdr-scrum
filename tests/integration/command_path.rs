//! The `PATH` of the setup and the Definition of Done checks.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::fd::BorrowedFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use rustix::process::{Pid, ioctl_tiocsctty, setsid, test_kill_process};
use serde_json::Value;

use crate::common::{
    fake_herdr, git_init, open_terminal, scrum_json, walk_to_review, write_config, write_script,
};

/// The setup and the check run `probe`, which only the user's shell finds.
const SETTINGS: &str = r#"
workspace_mode = "worktree"
[worktree]
setup = "probe setup"
[dod]
items = [{ text = "probed", check = "probe check" }]
enforce = "block"
"#;

/// A user whose shell is bash, and a board with S-1 in Ready and S-2 in Review.
struct User {
    home: tempfile::TempDir,
    project: PathBuf,
    herdr: PathBuf,
    log: PathBuf,
}

impl User {
    /// `startup` comes first in the startup file of the shell, which then adds the
    /// directory of `probe` to `PATH`.
    fn new(startup: &str) -> Self {
        let home = tempfile::tempdir().expect("tempdir");
        let project = home.path().join("demo-project");
        fs::create_dir(&project).expect("project dir");
        git_init(&project);
        let (herdr, log) = fake_herdr(home.path());
        let user = Self {
            home,
            project,
            herdr,
            log,
        };

        let tools = user.path("tools");
        fs::create_dir(&tools).expect("mkdir");
        write_script(
            tools.join("probe"),
            format!(
                "#!/bin/sh\necho \"$1 $PATH\" >>'{}'\n",
                user.path("probed").display()
            ),
        );
        let startup = format!(
            "echo $$ >>~/asked\n{startup}\nexport PATH=\"{}:$PATH\"\n",
            tools.display()
        );
        fs::write(user.path(".bash_profile"), startup).expect("write");

        write_config(&user.path("config"), SETTINGS);
        for title in ["to start", "to accept"] {
            user.json(&["item", "new", title, "--json"]);
        }
        user.json(&["item", "move", "S-1", "ready", "--json"]);
        let (state, config) = (user.path("state"), user.path("config"));
        walk_to_review(&state, &config, &user.project, "S-2");
        user
    }

    fn path(&self, name: &str) -> PathBuf {
        self.home.path().join(name)
    }

    fn json(&self, args: &[&str]) -> Value {
        scrum_json(
            &self.path("state"),
            &self.path("config"),
            &self.project,
            args,
        )
    }

    fn status(&self, key: &str) -> String {
        let shown = self.json(&["item", "show", key, "--json"]);
        let status = shown["item"]["status"].as_str();
        status.expect("status").to_string()
    }

    /// herdr-scrum in the environment of a Herdr server that no terminal started.
    fn scrum(&self, args: &[&str]) -> Command {
        self.within_herdr(env!("CARGO_BIN_EXE_herdr-scrum"), args)
    }

    fn within_herdr(&self, program: &str, args: &[&str]) -> Command {
        let mut command = Command::new(program);
        command
            .args(args)
            .current_dir(&self.project)
            .env("HOME", self.home.path())
            .env("SHELL", "/bin/bash")
            .env("PATH", "/usr/bin:/bin")
            // A test that kills herdr-scrum leaves a file there.
            .env("TMPDIR", self.home.path())
            .env("HERDR_PLUGIN_STATE_DIR", self.path("state"))
            .env("HERDR_PLUGIN_CONFIG_DIR", self.path("config"))
            .env("HERDR_BIN_PATH", &self.herdr)
            .env("FAKE_HERDR_LOG", &self.log)
            .env_remove("HERDR_PLUGIN_ID")
            .env_remove("HERDR_PLUGIN_CONTEXT_JSON")
            .env_remove("HERDR_PANE_ID");
        command
    }

    /// What `probe` was called for, and the `PATH` it had.
    fn probed(&self) -> Vec<(String, String)> {
        let lines = fs::read_to_string(self.path("probed")).unwrap_or_default();
        let call = |line: &str| line.split_once(' ').map(|(a, b)| (a.into(), b.into()));
        lines.lines().filter_map(call).collect()
    }

    /// How often the shell has read its startup file.
    fn times_asked(&self) -> usize {
        let asked = fs::read_to_string(self.path("asked")).unwrap_or_default();
        asked.lines().count()
    }
}

/// Give `command` the variable that Herdr sets for plugins.
fn of_plugin(mut command: Command) -> Command {
    command.env("HERDR_PLUGIN_ID", "maybewaityou.scrum");
    command
}

/// Have Herdr start `command`, as an action or a hook of the plugin.
fn from_herdr(command: Command) -> Command {
    let mut command = of_plugin(command);
    // SAFETY: `setsid` may be called between fork and exec.
    unsafe {
        command.pre_exec(|| Ok(setsid().map(|_| ())?));
    }
    command
}

/// Have `command` be the first process in `terminal`.
fn in_terminal(mut command: Command, terminal: &File) -> Command {
    let handle = || Stdio::from(terminal.try_clone().expect("clone the terminal"));
    command.stdin(handle()).stdout(handle()).stderr(handle());
    // SAFETY: both functions may be called between fork and exec, and stdin is open.
    unsafe {
        command.pre_exec(|| {
            setsid()?;
            Ok(ioctl_tiocsctty(BorrowedFd::borrow_raw(0))?)
        });
    }
    command
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < deadline, "waited in vain: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn is_running(pid_file: &Path) -> bool {
    let pid = fs::read_to_string(pid_file).expect("a pid file");
    let pid = pid.lines().next().and_then(|pid| pid.parse().ok());
    test_kill_process(pid.and_then(Pid::from_raw).expect("a pid")).is_ok()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// The startup file writes to the terminal, reads the keys and leaves a process
/// behind, all of which it could do if it had the terminal of the board.
#[test]
fn a_board_in_herdr_runs_setup_and_checks_with_the_path_of_the_shell() {
    let user = User::new(
        "echo NOISE; echo NOISE >&2; echo NOISE >/dev/tty\n\
         read -r key; read -r key </dev/tty\n\
         sleep 300 & echo $! >~/left",
    );
    let (mut keys, terminal) = open_terminal();
    let mut screen = keys.try_clone().expect("clone the terminal");
    let command = in_terminal(user.scrum(&["board"]), &terminal);
    let mut board = of_plugin(command).spawn().expect("run the board");
    drop(terminal);
    // It writes nothing before it is ready for keys.
    let mut shown = vec![0];
    screen.read_exact(&mut shown).expect("the board starts");
    let reader = std::thread::spawn(move || {
        // On Linux the end of a terminal is an error.
        let _ = screen.read_to_end(&mut shown);
        String::from_utf8_lossy(&shown).into_owned()
    });
    let mut press = |text: &str| keys.write_all(text.as_bytes()).expect("press keys");

    // Ready is the second column, and Start the third field.
    press("ls\t\t\r");
    wait_until("S-1 starts", || user.status("S-1") == "in_progress");
    // Review is the fifth column. The board selects S-1 once more when it notices
    // that the start is over, so the keys may have to be pressed again.
    wait_until("S-2 is accepted", || {
        press("hhhhhlllldy");
        std::thread::sleep(Duration::from_millis(300));
        user.status("S-2") == "done"
    });
    press("q");
    let status = board.wait().expect("wait for the board");
    let shown = reader.join().expect("the screen");

    assert!(status.success(), "{status}: {shown}");
    assert!(!shown.contains("NOISE"), "{shown}");
    let probed = user.probed();
    let calls: Vec<_> = probed.iter().map(|(call, _)| call.as_str()).collect();
    assert_eq!(calls, ["setup", "check"]);
    let first = format!("{}:", user.path("tools").display());
    assert!(probed.iter().all(|(_, path)| path.starts_with(&first)));
    assert_eq!(user.times_asked(), 1);
    wait_until("nothing is left", || !is_running(&user.path("left")));
}

/// Automatic Acceptance runs checks in a hook, which has no terminal.
#[test]
fn a_hook_of_herdr_uses_the_path_of_the_shell_as_well() {
    let user = User::new("");

    let accept = user.scrum(&["item", "move", "S-2", "done"]);
    let output = from_herdr(accept).output().expect("run herdr-scrum");

    assert!(output.status.success(), "{output:?}");
    assert_eq!(user.probed()[0].0, "check");
    assert_eq!(user.times_asked(), 1);
}

#[test]
fn a_command_in_a_terminal_keeps_its_path() {
    let user = User::new("");
    let own = format!("{}:/usr/bin:/bin", user.path("tools").display());

    // Not from Herdr at all.
    let mut check = user.scrum(&["item", "check", "S-2"]);
    let output = check.env("PATH", &own).output().expect("run herdr-scrum");
    assert!(output.status.success(), "{output:?}");

    // In a terminal that was opened from the board, and inherited its environment.
    let (mut screen, terminal) = open_terminal();
    let scrum = env!("CARGO_BIN_EXE_herdr-scrum");
    let line = format!("set -m; '{scrum}' item start S-1; exit $?");
    let mut shell = user.within_herdr("/bin/bash", &["-c", &line]);
    shell.env("PATH", &own);
    let mut shell = of_plugin(in_terminal(shell, &terminal))
        .spawn()
        .expect("run a shell");
    drop(terminal);
    let mut shown = Vec::new();
    let _ = screen.read_to_end(&mut shown);
    let status = shell.wait().expect("wait for the shell");
    let shown = String::from_utf8_lossy(&shown);
    assert!(status.success(), "{status}: {shown}");

    assert_eq!(
        user.probed(),
        [("check".into(), own.clone()), ("setup".into(), own)]
    );
    assert_eq!(user.times_asked(), 0);
}

#[test]
fn without_the_path_of_the_shell_a_failure_says_so() {
    let user = User::new("");
    for (shell, why) in [
        ("", "$SHELL is not set"),
        ("/usr/bin/false", "/usr/bin/false ended without telling it"),
    ] {
        let run = |args: &[&str]| {
            let mut command = user.scrum(args);
            if shell.is_empty() {
                command.env_remove("SHELL");
            } else {
                command.env("SHELL", shell);
            }
            from_herdr(command).output().expect("run herdr-scrum")
        };
        let note =
            format!("(this ran with the PATH of Herdr instead of that of your shell: {why})");

        for args in [
            ["item", "start", "S-1"].as_slice(),
            &["item", "move", "S-2", "done"],
        ] {
            let output = run(args);
            assert!(!output.status.success(), "{output:?}");
            let stderr = stderr(&output);
            assert!(stderr.contains("not found"), "{stderr}");
            assert!(stderr.contains(&note), "{stderr}");
        }

        let shown = user.json(&["item", "show", "S-2", "--json"]);
        assert!(shown.to_string().contains(&note), "{shown}");
    }

    // What needs nothing from the shell works all the same.
    write_config(
        &user.path("config"),
        &SETTINGS.replace("probe check", "test \\\"$PATH\\\" = /usr/bin:/bin"),
    );
    let mut accept = user.scrum(&["item", "move", "S-2", "done"]);
    accept.env_remove("SHELL");
    let output = from_herdr(accept).output().expect("run herdr-scrum");
    assert!(output.status.success(), "{output:?}");
    assert!(!stderr(&output).contains("PATH of Herdr"), "{output:?}");
}

/// A process that was killed leaves its temporary files behind, and a later one can
/// get the same process id. `exec` keeps the id of the shell that puts them there.
#[test]
fn files_left_by_a_process_with_the_same_id_do_no_harm() {
    const LEAVE_FILES: &str = r#"
for count in 0 1 2 3; do
  echo "left behind" >"$TMPDIR/herdr-scrum-output-$$-$count" || exit
done
exec "$0" "$@"
"#;
    let user = User::new("");
    let scrum = env!("CARGO_BIN_EXE_herdr-scrum");

    for (args, call) in [
        (["item", "start", "S-1"].as_slice(), "setup"),
        (&["item", "move", "S-2", "done"], "check"),
    ] {
        let temp = user.path(call);
        fs::create_dir(&temp).expect("mkdir");
        // Other programs use the directory too: Git on macOS may keep a cache there.
        fs::write(temp.join("cache"), b"\xff\0").expect("write");
        let mut command = user.within_herdr("/bin/sh", &["-c", LEAVE_FILES, scrum]);
        command.args(args).env("TMPDIR", &temp);
        let mut command = from_herdr(command);
        command.stdin(Stdio::null());
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let child = command.spawn().expect("run herdr-scrum");
        let id = child.id();
        let output = child.wait_with_output().expect("wait for herdr-scrum");
        assert!(output.status.success(), "{output:?}");

        // It has the `PATH` of the shell, so the answer of the shell arrived too.
        let probed = user.probed();
        let (last, path) = probed.last().expect("a call");
        assert_eq!(last, call);
        assert!(path.starts_with(&format!("{}:", user.path("tools").display())));

        for count in 0..4 {
            let left = temp.join(format!("herdr-scrum-output-{id}-{count}"));
            assert_eq!(fs::read_to_string(left).expect("read"), "left behind\n");
        }
    }

    let shown = user.json(&["item", "show", "S-2", "--json"]);
    assert_eq!(shown["dod"]["entries"][0]["check_passed"], true, "{shown}");
    assert!(!shown.to_string().contains("left behind"), "{shown}");
}

#[test]
fn without_a_temporary_directory_a_check_fails_with_the_reason() {
    let user = User::new("");

    let mut accept = user.scrum(&["item", "move", "S-2", "done"]);
    accept.env("TMPDIR", user.path("missing"));
    let output = accept.output().expect("run herdr-scrum");

    assert!(!output.status.success(), "{output:?}");
    let shown = user.json(&["item", "show", "S-2", "--json"]).to_string();
    assert!(
        shown.contains("could not run check: No such file"),
        "{shown}"
    );
}

/// Quitting the board ends herdr-scrum while it waits for the shell.
#[test]
fn a_shell_does_not_outlive_the_board() {
    let user = User::new("sleep 300");
    let start = user.scrum(&["item", "start", "S-1"]);
    let mut start = from_herdr(start).spawn().expect("run herdr-scrum");
    wait_until("the shell is asked", || user.times_asked() == 1);
    assert!(is_running(&user.path("asked")));

    start.kill().expect("kill");
    start.wait().expect("wait");

    wait_until("the shell ends", || !is_running(&user.path("asked")));
    assert!(user.probed().is_empty());
}
