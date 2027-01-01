//! `herdr-scrum push`: showing what is merged, asking once, and pushing exactly that.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use crate::common::{
    for_at_most, git, git_init, git_run, herdr_scrum, output_within_at_most, path_with_git,
    try_in_terminal, write_script,
};

/// A board whose repository has the remote `origin`, a bare repository next to it. That has the
/// first commit of `main`, and the merge of S-1 is missing there.
pub struct Desk {
    temp: tempfile::TempDir,
    project: PathBuf,
}

impl Desk {
    pub fn new() -> Self {
        let temp = tempfile::tempdir().expect("tempdir");
        let project = temp.path().join("demo");
        fs::create_dir(&project).expect("mkdir");
        git_init(&project);
        let desk = Self { temp, project };
        let origin = desk.origin();
        let origin = origin.to_str().expect("UTF-8");
        git_run(
            desk.temp.path(),
            &["init", "-q", "--bare", "-b", "main", origin],
        );
        git_run(&desk.project, &["remote", "add", "origin", origin]);
        git_run(&desk.project, &["push", "-q", "-u", "origin", "main"]);
        desk.ok(&["item", "new", "Show the orders"]);
        git_run(&desk.project, &["switch", "-q", "-c", "scrum/demo/s-1"]);
        git_run(
            &desk.project,
            &["commit", "-q", "--allow-empty", "-m", "work"],
        );
        git_run(&desk.project, &["switch", "-q", "main"]);
        let merge = ["merge", "-q", "--no-ff", "scrum/demo/s-1"];
        git_run(&desk.project, &merge);
        desk
    }

    pub fn origin(&self) -> PathBuf {
        self.temp.path().join("origin.git")
    }

    pub fn command(&self, args: &[&str]) -> Command {
        let mut command = herdr_scrum();
        command
            .args(args)
            .current_dir(&self.project)
            .env("HERDR_PLUGIN_STATE_DIR", self.temp.path().join("state"))
            .env("HERDR_PLUGIN_CONFIG_DIR", self.temp.path().join("config"))
            .env("HERDR_BIN_PATH", "/nonexistent/herdr")
            .env_remove("HERDR_PLUGIN_CONTEXT_JSON")
            .env_remove("HERDR_PANE_ID");
        // What the user may have set for their own pushes.
        for name in [
            "GIT_TERMINAL_PROMPT",
            "GIT_SSH_COMMAND",
            "GIT_SSH",
            "GIT_ASKPASS",
        ] {
            command.env_remove(name);
        }
        command.env_remove("SSH_ASKPASS");
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().expect("run herdr-scrum")
    }

    /// The directory with the repository, its remote and the database.
    pub fn root(&self) -> &Path {
        self.temp.path()
    }

    /// Have this be the `pre-push` hook of the user.
    pub fn set_hook(&self, script: &str) {
        let hook = self.project.join(".git/hooks/pre-push");
        write_script(hook, format!("#!/bin/sh\n{script}\n"));
    }

    fn ok(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).expect("UTF-8")
    }

    pub fn here(&self) -> String {
        git(&self.project, &["rev-parse", "main"])
    }

    pub fn there(&self) -> String {
        git(&self.origin(), &["rev-parse", "main"])
    }

    /// Have `origin` be at this address instead.
    pub fn set_address(&self, address: &str) {
        git_run(&self.project, &["remote", "set-url", "origin", address]);
    }

    /// What a failed push says. It ends long before the real limits.
    fn refused(&self, mut command: Command) -> String {
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let output = output_within_at_most(command, Duration::from_secs(30), "the push");
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert_eq!(output.stdout, b"", "{output:?}");
        String::from_utf8(output.stderr).expect("UTF-8")
    }
}

fn short(commit: &str) -> &str {
    &commit[..7]
}

#[test]
fn the_human_confirms_once_what_is_pushed() {
    let desk = Desk::new();
    let (here, before) = (desk.here(), desk.there());
    let origin = desk.origin();
    let shown = format!(
        "board: demo\nfrom:  main, at {}\nto:    main on origin ({}), at {} there\n\n\
         2 commits, with the work of 1 item:\n  S-1 Show the orders (Backlog)\n",
        short(&here),
        origin.display(),
        short(&before)
    );
    assert_eq!(desk.ok(&["push", "--dry-run"]), shown);

    // Nobody is there to ask.
    let output = desk.run(&["push"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&output.stdout), shown);
    let says = String::from_utf8_lossy(&output.stderr);
    assert!(
        says.contains("nothing was pushed: a human has to confirm it"),
        "{says}"
    );
    assert!(says.contains("--yes"), "{says}");

    for no in ["n\n", "\n"] {
        // The terminal shows the keys as well, maybe in the middle of the question.
        let (status, output) = try_in_terminal(desk.command(&["push"]), no);
        assert_eq!(status.code(), Some(1), "{output}");
        assert!(output.contains("? [y/N] "), "{output}");
        assert!(output.contains("Push 2 commits to origin/main"), "{output}");
        assert!(output.contains("nothing was pushed"), "{output}");
    }
    assert_eq!(desk.there(), before);

    let (status, output) = try_in_terminal(desk.command(&["push"]), "y\n");
    assert!(status.success(), "{output}");
    assert_eq!(output.matches("[y/N]").count(), 1, "{output}");
    let pushed = format!(
        "pushed 2 commits to origin/main, which is at {} now",
        short(&here)
    );
    assert!(output.contains(&pushed), "{output}");
    assert_eq!(desk.there(), here);
    let history = desk.ok(&["item", "show", "S-1"]);
    let note = format!("Test pushed it to origin/main at {}", short(&here));
    assert!(history.contains(&note), "{history}");

    let again = desk.ok(&["push"]);
    assert!(
        again.ends_with("Nothing to push: all commits are there.\n"),
        "{again}"
    );
}

#[test]
fn a_script_gets_the_same_as_json() {
    let desk = Desk::new();
    let (here, before) = (desk.here(), desk.there());
    let mut expected = json!({
        "board": "demo",
        "branch": "main",
        "commit": here,
        "remote": "origin",
        "addresses": [desk.origin()],
        "remote_branch": "main",
        "remote_commit": before,
        "commits": 2,
        "items": [{ "key": "S-1", "title": "Show the orders", "status": "backlog" }],
        "pushed": false,
    });
    let json = |args: &[&str]| -> Value {
        serde_json::from_str(&desk.ok(args)).expect("only JSON on stdout")
    };
    assert_eq!(json(&["push", "--dry-run", "--json"]), expected);
    assert_eq!(desk.there(), before);

    // A merge while the hook runs, whose output is no part of the JSON.
    let hook = "#!/bin/sh\necho all tests passed\nunset GIT_DIR\n\
                git commit -q --allow-empty -m later\n";
    let hooks = desk.project.join(".git/hooks");
    fs::create_dir_all(&hooks).expect("mkdir");
    write_script(hooks.join("pre-push"), hook);
    let output = desk.run(&["push", "--yes", "--json"]);
    assert!(output.status.success(), "{output:?}");
    let says = String::from_utf8_lossy(&output.stderr);
    assert!(says.contains("all tests passed\n"), "{says}");
    expected["pushed"] = json!(true);
    expected["left"] = json!({ "commits": 1, "items": [] });
    let pushed: Value = serde_json::from_slice(&output.stdout).expect("only JSON on stdout");
    assert_eq!(pushed, expected);
    assert_eq!(desk.there(), here);
    assert_ne!(desk.here(), here);

    // What the hook says is shown once.
    write_script(
        hooks.join("pre-push"),
        "#!/bin/sh\necho a test failed\nexit 1\n",
    );
    let says = desk.refused(desk.command(&["push", "--yes", "--json"]));
    assert_eq!(says.matches("a test failed").count(), 1, "{says}");
    assert!(
        says.contains("nothing was pushed to main on origin"),
        "{says}"
    );
    assert_eq!(desk.there(), here);

    fs::remove_file(hooks.join("pre-push")).expect("remove the hook");
    let shown = desk.ok(&["push", "--yes"]);
    assert!(
        shown.contains("\n1 commit, from no item of this board\n"),
        "{shown}"
    );
    assert_eq!(desk.there(), desk.here());
}

#[test]
fn nothing_is_pushed_without_a_remote_or_over_the_commits_of_others() {
    let desk = Desk::new();
    let other = desk.temp.path().join("other");
    let (origin, path) = (desk.origin(), other.to_str().expect("UTF-8"));
    let clone = ["clone", "-q", origin.to_str().expect("UTF-8"), path];
    git_run(desk.temp.path(), &clone);
    git_run(&other, &["commit", "-q", "--allow-empty", "-m", "theirs"]);
    git_run(&other, &["push", "-q", "origin", "main"]);
    let theirs = desk.there();
    for args in [&["push", "--yes"][..], &["push", "--dry-run"]] {
        let says = desk.refused(desk.command(args));
        let why = "nothing was pushed: main on origin has 1 commit that main lacks";
        assert!(says.contains(why), "{says}");
        assert!(says.contains("pull --no-rebase origin main\n"), "{says}");
    }
    assert_eq!(desk.there(), theirs);
    assert!(!git(&desk.project, &["log", "--format=%s", "main"]).contains("theirs"));

    git_run(&desk.project, &["branch", "--unset-upstream", "main"]);
    let says = desk.refused(desk.command(&["push", "--yes"]));
    assert!(
        says.contains("do not say where main is pushed to"),
        "{says}"
    );
    assert!(
        says.contains("branch --set-upstream-to=origin/main main\n"),
        "{says}"
    );
}

/// A server on this computer that wants to know who asks, whoever that is. It runs until the
/// tests end.
fn server_with_a_password() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let address = listener.local_addr().expect("its address").to_string();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut request: Vec<u8> = Vec::new();
            let mut part = [0; 1024];
            while !request.windows(4).any(|end| end == &b"\r\n\r\n"[..]) {
                match stream.read(&mut part) {
                    Ok(length @ 1..) => request.extend(&part[..length]),
                    _ => break,
                }
            }
            let _ = stream.write_all(
                b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"git\"\r\n\
                  Content-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
    });
    address
}

#[test]
fn a_password_is_neither_asked_for_nor_shown() {
    let desk = Desk::new();
    let host = server_with_a_password();
    // In a terminal, where Git could ask, the command still ends by itself.
    for (user, says) in [
        ("", "could not read Username"),
        ("alice@", "could not read Password"),
        ("alice:s3cret@", "Authentication failed"),
    ] {
        desk.set_address(&format!("http://{user}{host}/b.git"));
        let (status, output) = try_in_terminal(desk.command(&["push", "--yes"]), "");
        assert_eq!(status.code(), Some(1), "{output}");
        assert!(output.contains("nothing was pushed"), "{output}");
        assert!(output.contains(says), "{output}");
        assert!(output.contains(&format!("http://{host}")), "{output}");
        assert!(output.contains("credential helper"), "{output}");
        assert!(
            !output.contains("alice") && !output.contains("s3cret"),
            "{output}"
        );
    }

    // The same where the remote can be reached, in all that is printed and recorded.
    let bare = desk.origin();
    desk.set_address("http://alice:s3cret@host/b.git");
    let replaced = format!("url.{}.insteadOf", bare.display());
    let address = "http://alice:s3cret@host/b.git";
    git_run(&desk.project, &["config", &replaced, address]);
    git_run(
        &desk.project,
        &["config", "branch.main.pushRemote", address],
    );
    let hook = "#!/bin/sh\necho \"pushing to $1\"\n";
    let hooks = desk.project.join(".git/hooks");
    fs::create_dir_all(&hooks).expect("mkdir");
    write_script(hooks.join("pre-push"), hook);
    let mut all = String::new();
    for args in [
        &["push", "--dry-run", "--json"][..],
        &["push", "--yes"],
        &["item", "show", "S-1"],
    ] {
        let output = desk.run(args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        all.push_str(&String::from_utf8_lossy(&output.stdout));
        all.push_str(&String::from_utf8_lossy(&output.stderr));
    }
    assert!(all.contains("pushing to http://host/b.git"), "{all}");
    assert!(all.contains("pushed it to http://host/b.git"), "{all}");
    assert!(!all.contains("alice") && !all.contains("s3cret"), "{all}");
    assert_eq!(desk.there(), desk.here());
}

/// Have `ssh` be a script, which is found before the real one.
fn with_ssh(desk: &Desk, mut command: Command, script: &str) -> Command {
    let bin = desk.temp.path().join("bin");
    fs::create_dir_all(&bin).expect("mkdir");
    write_script(bin.join("ssh"), script);
    let path = path_with_git(&std::env::var("PATH").unwrap_or_default());
    command.env("PATH", format!("{}:{path}", bin.display()));
    command
}

#[test]
fn ssh_asks_nothing_and_cannot_keep_the_command_waiting() {
    let desk = Desk::new();
    desk.set_address("git@host.invalid:team/b.git");
    let tests = std::process::id();
    let asks = format!(
        "#!/bin/sh\n[ \"$1 $2\" = \"-o BatchMode=yes\" ] || \
         {{ for _ in $(seq 600); do kill -0 {tests} 2>/dev/null || exit 1; sleep 0.1; done; exit 1; }}\n\
         echo 'git@host.invalid: Permission denied (publickey).' >&2\nexit 255\n"
    );
    let says = desk.refused(with_ssh(&desk, desk.command(&["push", "--yes"]), &asks));
    assert!(
        says.contains("\nhost.invalid: Permission denied (publickey).\n"),
        "{says}"
    );
    assert!(says.contains("`ssh-add`"), "{says}");

    // Whoever has said how to run `ssh` gets just that.
    let own = "#!/bin/sh\necho \"own: $1\" >&2\nexit 255\n";
    let mut command = with_ssh(&desk, desk.command(&["push", "--yes"]), own);
    command.env("GIT_SSH_COMMAND", "ssh -v");
    let says = desk.refused(command);
    assert!(says.contains("own: -v\n"), "{says}");

    let pid = desk.temp.path().join("pid");
    let silent = format!(
        "#!/bin/sh\necho $$ > {}\n{}\n",
        pid.display(),
        for_at_most(60, desk.temp.path())
    );
    let mut command = with_ssh(&desk, desk.command(&["push", "--yes"]), &silent);
    command.env("HERDR_SCRUM_TEST_REMOTE_LIMIT_MS", "1000");
    let says = desk.refused(command);
    assert!(
        says.contains("nothing was pushed: origin did not answer within 1 s"),
        "{says}"
    );
    assert!(says.contains("ls-remote origin main`"), "{says}");
    assert!(!is_left(&pid), "the silent one still runs");
}

/// Whether the process is still there that has written its number to `file`, if it got to that.
fn is_left(file: &Path) -> bool {
    let Ok(pid) = fs::read_to_string(file) else {
        return false;
    };
    let asked = Command::new("kill").args(["-0", pid.trim()]).output();
    asked.expect("run kill").status.success()
}

/// A push address of its own, other than the address that Git fetches from, is what counts and
/// what the push goes to.
#[test]
fn a_push_address_of_its_own_is_what_counts_and_receives_the_push() {
    let desk = Desk::new();
    let base = desk.there();
    let merged = desk.here();
    let project = desk.root().join("demo");
    let pushed = desk.root().join("pushed.git");
    let pushed_path = pushed.to_str().expect("UTF-8");
    git_run(
        desk.root(),
        &["init", "-q", "--bare", "-b", "main", pushed_path],
    );
    let first = format!("{base}:refs/heads/main");
    git_run(&project, &["push", "-q", pushed_path, &first]);
    // The address that Git fetches from has everything; the push address does not.
    git_run(&project, &["push", "-q", "origin", "main"]);
    git_run(&project, &["config", "remote.origin.pushurl", pushed_path]);

    let json: Value = serde_json::from_str(&desk.ok(&["push", "--dry-run", "--json"]))
        .expect("only JSON on stdout");
    assert_eq!(json["remote_commit"], base);
    assert_eq!(json["commits"], 2);
    assert_eq!(json["items"][0]["key"], "S-1");
    assert_eq!(json["addresses"], json!([pushed_path]));
    assert!(json.get("compared_with").is_none(), "{json}");
    assert_eq!(desk.there(), merged);
    let text = desk.ok(&["push", "--dry-run"]);
    let at = &base[..7];
    assert!(
        text.contains(&format!(
            "to:    main on origin ({pushed_path}), at {at} there"
        )),
        "{text}"
    );
    assert!(
        text.contains("\n2 commits, with the work of 1 item:\n"),
        "{text}"
    );

    desk.ok(&["push", "--yes"]);
    assert_eq!(git(&pushed, &["rev-parse", "main"]), merged);
}

/// Git pushes to all of them, and the first is the one that says what is missing.
#[test]
fn with_several_push_addresses_the_first_is_the_one_compared_with() {
    let desk = Desk::new();
    let base = desk.there();
    let merged = desk.here();
    let project = desk.root().join("demo");
    let first = desk.root().join("first.git");
    let second = desk.root().join("second.git");
    let (first_path, second_path) = (
        first.to_str().expect("UTF-8"),
        second.to_str().expect("UTF-8"),
    );
    for target in [first_path, second_path] {
        git_run(desk.root(), &["init", "-q", "--bare", "-b", "main", target]);
        let tip = format!("{base}:refs/heads/main");
        git_run(&project, &["push", "-q", target, &tip]);
    }
    git_run(&project, &["push", "-q", "origin", "main"]);
    for target in [first_path, second_path] {
        git_run(
            &project,
            &["config", "--add", "remote.origin.pushurl", target],
        );
    }
    let json: Value = serde_json::from_str(&desk.ok(&["push", "--dry-run", "--json"]))
        .expect("only JSON on stdout");
    assert_eq!(json["addresses"], json!([first_path, second_path]));
    assert_eq!(json["compared_with"], first_path);
    assert_eq!(json["remote_commit"], base);
    assert_eq!(json["commits"], 2);
    let text = desk.ok(&["push", "--dry-run"]);
    assert!(
        text.contains(&format!(
            "compared with {first_path} (the first push address)"
        )),
        "{text}"
    );
    assert!(text.contains(&format!("at {} there", &base[..7])), "{text}");

    desk.ok(&["push", "--yes"]);
    assert_eq!(git(&first, &["rev-parse", "main"]), merged);
    assert_eq!(git(&second, &["rev-parse", "main"]), merged);
}

/// The advice about a password comes only when Git could not log in. A hook or the remote
/// refusing the push does not bring it, and the hook sees the environment of the user.
#[test]
fn a_hook_or_the_remote_refuses_without_advice_about_passwords() {
    let desk = Desk::new();
    let project = desk.root().join("demo");
    let env_file = desk.root().join("hook-env");
    desk.set_hook(&format!(
        "echo \"$LC_ALL\" > '{}'\necho 'a test failed' >&2\nexit 1",
        env_file.display()
    ));
    let mut command = desk.command(&["push", "--yes", "--json"]);
    command.env("LC_ALL", "POSIX");
    let says = desk.refused(command);
    assert!(says.contains("a test failed"), "{says}");
    assert!(
        says.contains("nothing was pushed to main on origin"),
        "{says}"
    );
    assert!(!says.contains("If a password is missing"), "{says}");
    assert_eq!(
        fs::read_to_string(&env_file).expect("the hook ran").trim(),
        "POSIX"
    );
    fs::remove_file(project.join(".git/hooks/pre-push")).expect("remove the hook");

    let hook = desk.origin().join("hooks/pre-receive");
    fs::create_dir_all(hook.parent().expect("a directory")).expect("mkdir");
    write_script(&hook, "#!/bin/sh\necho 'protected branch' >&2\nexit 1\n");
    let says = desk.refused(desk.command(&["push", "--yes", "--json"]));
    assert!(says.contains("protected branch"), "{says}");
    assert!(!says.contains("If a password is missing"), "{says}");
    fs::remove_file(&hook).expect("remove the remote hook");
}

/// Git says in the language of the user, so the question whether it could not log in is asked
/// again in English, without hooks and without pushing.
#[test]
fn only_a_failure_to_log_in_comes_with_advice_about_passwords() {
    let desk = Desk::new();
    let bin = desk.root().join("bin");
    fs::create_dir(&bin).expect("bin");
    let real = path_with_git(&std::env::var("PATH").expect("PATH"));
    let (log, message) = (desk.root().join("git-log"), desk.root().join("git-message"));
    let script = format!(
        "#!/bin/sh\ncase \" $* \" in\n  *' push '*) \
         echo \"${{LC_ALL-unset}}|$*\" >> '{}'\n    cat '{}' >&2\n    exit 128;;\nesac\n\
         PATH='{}' exec git \"$@\"\n",
        log.display(),
        message.display(),
        real,
    );
    write_script(bin.join("git"), script);
    let run = |text: &str| {
        fs::write(&message, text).expect("message");
        let _ = fs::remove_file(&log);
        let mut command = desk.command(&["push", "--yes", "--json"]);
        command
            .env("PATH", format!("{}:{}", bin.display(), real))
            .env("LC_ALL", "POSIX");
        let output = command.output().expect("run herdr-scrum");
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let calls = fs::read_to_string(&log).unwrap_or_default();
        let calls: Vec<String> = calls.lines().map(str::to_string).collect();
        (String::from_utf8_lossy(&output.stderr).into_owned(), calls)
    };

    let (says, calls) = run("fatal: Authentication failed for 'https://host/repo.git'");
    assert!(
        says.contains("nothing was pushed to main on origin"),
        "{says}"
    );
    assert!(says.contains("If a password is missing"), "{says}");
    assert_eq!(calls.len(), 2, "{calls:?}");
    let probe = calls
        .iter()
        .find(|call| call.contains("--dry-run"))
        .unwrap_or_else(|| panic!("no probe: {calls:?}"));
    assert!(probe.starts_with("C|"), "{probe}");
    assert!(probe.contains("--no-verify"), "{probe}");
    let push = calls
        .iter()
        .find(|call| !call.contains("--dry-run"))
        .unwrap_or_else(|| panic!("no push: {calls:?}"));
    assert!(
        push.starts_with("POSIX|"),
        "the hook keeps the environment of the user: {push}"
    );

    let (says, calls) =
        run("fatal: unable to access 'https://host/repo.git/': Could not resolve host: host");
    assert!(
        says.contains("nothing was pushed to main on origin"),
        "{says}"
    );
    assert!(!says.contains("If a password is missing"), "{says}");
    assert_eq!(calls.len(), 2, "{calls:?}");
}

/// What is set as a push address keeps its user and password out of everything that is shown.
#[test]
fn a_push_address_keeps_its_user_and_password_out_of_the_output() {
    let desk = Desk::new();
    let host = server_with_a_password();
    let pushurl = format!("http://alice:s3cret@{host}/push.git");
    let project = desk.root().join("demo");
    git_run(&project, &["config", "remote.origin.pushurl", &pushurl]);
    let says = desk.refused(desk.command(&["push", "--yes"]));
    assert!(says.contains(&format!("http://{host}")), "{says}");
    assert!(says.contains("cannot be asked where main is"), "{says}");
    assert!(
        !says.contains("alice") && !says.contains("s3cret"),
        "{says}"
    );
}
