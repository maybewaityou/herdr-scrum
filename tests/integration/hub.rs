//! `hub`: this computer connected to a stand-in for the hub, and what the other commands
//! make of that.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use jiff::SignedDuration;
use serde_json::{Value, json};

use crate::common::{PATIENCE, write_script};
use crate::test_hub::{Fault, TestHub, code, contents};
use crate::watch::Home;

/// The code from the web page of the hub, for the first machine.
fn connect(home: &Home, hub: &TestHub, name: &str) {
    home.ok(&["hub", "connect", &hub.first_code(name)]);
}

fn hub_status(home: &Home) -> Value {
    serde_json::from_str(&home.ok(&["hub", "status", "--json"])).expect("json")
}

/// What `hub.json` has, which nothing else may show.
pub fn secrets(home: &Home) -> [String; 2] {
    let text = fs::read_to_string(home.path("state/hub.json")).expect("hub.json");
    let file: Value = serde_json::from_str(&text).expect("json");
    ["token", "key"].map(|name| file[name].as_str().expect("a text").to_string())
}

fn with_stdin(home: &Home, args: &[&str], text: &str) -> Output {
    let mut child = home
        .command(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run herdr-scrum");
    let mut stdin = child.stdin.take().expect("stdin");
    stdin.write_all(text.as_bytes()).expect("write");
    drop(stdin);
    child.wait_with_output().expect("wait")
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).expect("utf-8")
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).expect("utf-8")
}

/// What a command that fails says.
fn refused(home: &Home, args: &[&str]) -> String {
    let output = home.run(args);
    assert!(!output.status.success(), "{args:?}: {output:?}");
    stderr(&output)
}

fn error(code: &str, status: u16) -> Fault {
    Fault::Error {
        code: code.to_string(),
        status,
        data: json!({ "min": 2, "max": 3 }),
    }
}

#[test]
fn the_first_machine_connects_and_adds_another_one() {
    let hub = TestHub::start();
    let mac = Home::new();
    assert_eq!(
        mac.ok(&["hub", "status"]),
        "hub: not connected (`herdr-scrum hub connect CODE`)\n"
    );
    assert_eq!(hub_status(&mac), json!({ "connected": false }));

    // From the standard input, as a paste or a file has it.
    let code = format!("  {}\n", hub.first_code("mac"));
    let output = with_stdin(&mac, &["hub", "connect", "-"], &code);
    assert!(output.status.success(), "{output:?}");
    let shown = stdout(&output);
    assert!(
        shown.starts_with("connected to the hub as mac\n"),
        "{shown}"
    );
    assert!(shown.contains("hub invite NAME"), "{shown}");
    assert!(stderr(&output).contains("herdr-scrum watch install"));

    let invited = mac.run(&["hub", "invite", "mini"]);
    assert!(invited.status.success(), "{invited:?}");
    // Nothing else, for `| pbcopy`.
    let code = stdout(&invited);
    assert_eq!(code.lines().count(), 1, "{code}");
    let about = stderr(&invited);
    for part in ["This code is a key", "not shown again", "hub connect -"] {
        assert!(about.contains(part), "{about}");
    }
    let [_, key] = secrets(&mac);
    assert_eq!(contents(&code)["key"], key);

    let mini = Home::new();
    let shown = mini.ok(&["hub", "connect", code.trim()]);
    assert!(shown.starts_with("connected to the hub as mini\n"));
    assert!(!shown.contains("hub invite"), "only the first can: {shown}");
    assert_eq!(secrets(&mini)[1], key, "all have the same one");
    assert_ne!(secrets(&mini)[0], secrets(&mac)[0]);
    let refused_there = refused(&mini, &["hub", "invite", "vps"]);
    assert!(refused_there.contains("only the first machine"));

    mac.ok(&["hub", "invite", "vps"]);
    hub.last_seen("mini", SignedDuration::from_mins(12));
    let shown = mac.ok(&["hub", "status"]);
    let platform = shown
        .lines()
        .find_map(|line| line.strip_prefix("    mac   "))
        .expect("this computer")
        .split_whitespace()
        .next()
        .expect("a platform");
    let version = env!("CARGO_PKG_VERSION");
    let blank = " ".repeat(platform.len() - 1);
    assert_eq!(
        shown,
        format!(
            "hub: {url}\n  this computer: mac\n\
             \x20 live connection: off (`herdr-scrum watch install`)\n\
             \x20 messages: all sent\n  machines:\n\
             \x20   mac   {platform}  {version}  this computer\n\
             \x20   mini  {platform}  {version}  offline 12m\n\
             \x20   vps   -{blank}  -{gap}  not connected yet\n",
            url = hub.url(),
            gap = " ".repeat(version.len() - 1),
        )
    );
    let status = hub_status(&mac);
    assert_eq!(status["machine"], "mac");
    assert_eq!(status["problem"], Value::Null);
    let machines = status["machines"].as_array().expect("machines").iter();
    let states: Vec<_> = machines
        .map(|machine| (machine["name"].clone(), machine["state"].clone()))
        .collect();
    assert_eq!(
        states,
        [
            (json!("mac"), json!("online")),
            (json!("mini"), json!("offline")),
            (json!("vps"), json!("never_connected")),
        ]
    );

    let revoked = mac.ok(&["hub", "revoke", "mini"]);
    assert!(revoked.starts_with("revoked mini;"), "{revoked}");
    assert_eq!(hub.machines(), ["mac", "vps"]);
    let shown = mini.ok(&["hub", "status"]);
    assert!(shown.contains("problem: the hub does not accept this computer any more"));
    assert_eq!(hub_status(&mini)["problem"]["kind"], "revoked");
    // A new code is all that it takes, although it was connected before.
    let code = mac.ok(&["hub", "invite", "mini"]);
    mini.ok(&["hub", "connect", code.trim()]);
    assert_eq!(hub_status(&mini)["problem"], Value::Null);

    let ended = mini.ok(&["hub", "disconnect"]);
    assert!(ended.contains("herdr-scrum hub revoke mini"), "{ended}");
    assert!(!mini.path("state/hub.json").exists());
    assert_eq!(
        mini.ok(&["hub", "disconnect"]),
        "this computer is not connected to a hub\n"
    );
    let ended = mac.ok(&["hub", "disconnect"]);
    assert!(ended.contains("this was the first machine"), "{ended}");
}

/// Every file below `dir`.
fn files(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("a directory") {
        let entry = entry.expect("an entry");
        if entry.file_type().expect("a type").is_dir() {
            files(&entry.path(), found);
        } else {
            found.push(entry.path());
        }
    }
}

#[test]
fn the_token_and_the_key_are_in_one_file_only() {
    let hub = TestHub::start();
    let mac = Home::new();
    let code = hub.first_code("mac");
    // The log of the timer has what its runs print, as with launchd.
    let mut said = String::new();
    let mut run = |args: &[&str]| {
        let output = mac.run(args);
        said += &(stdout(&output) + &stderr(&output));
    };
    // A code that is not complete, one that the hub refuses, and one that works.
    run(&["hub", "connect", &code[..code.len() - 9]]);
    hub.fail_once(error("MACHINE_REVOKED", 401));
    run(&["hub", "connect", &code]);
    // Even if the hub repeats what it was sent.
    let token = contents(&code)["token"]
        .as_str()
        .expect("token")
        .to_string();
    hub.fail_once(Fault::Message(format!("bad token {token}")));
    run(&["hub", "connect", &code]);
    run(&["hub", "connect", &code]);
    assert_eq!(secrets(&mac)[0], token);

    mac.ok(&["watch", "install"]);
    run(&["item", "new", "work", "--machine", "mac"]);
    let backup = mac.path("backup.json").display().to_string();
    for args in [
        &["hub", "status"][..],
        &["hub", "status", "--json"],
        &["item", "show", "S-1", "--json"],
        &["backup", "--json"],
        &["backup", "--out", &backup],
        &["export", "--json"],
        &["doctor"],
        &["hub", "invite", "mac"],
        &["hub", "revoke", "vps"],
    ] {
        run(args);
    }
    for fault in [
        Fault::Message(format!("bad token {token}")),
        Fault::Text(200, "<html>"),
        error("MACHINE_REVOKED", 401),
    ] {
        hub.fail(Some(fault));
        for args in [
            &["watch", "run"][..],
            &["watch", "status", "--json"],
            &["hub", "status", "--json"],
            &["doctor"],
            &["hub", "invite", "vps"],
        ] {
            run(args);
        }
    }

    // This one takes a while, because it may be over soon.
    hub.fail(Some(Fault::Disconnect));
    run(&["hub", "status"]);

    let file = mac.path("state/hub.json");
    let mode = fs::metadata(&file).expect("hub.json").permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let mut all = Vec::new();
    files(mac.temp.path(), &mut all);
    assert!(all.contains(&PathBuf::from(&backup)));
    let mut places = vec![("the output".to_string(), said.into_bytes())];
    for path in all.into_iter().filter(|path| *path != file) {
        // The parts of the fake Herdr are links to files of other tests.
        if let Ok(bytes) = fs::read(&path) {
            places.push((path.display().to_string(), bytes));
        }
    }
    let [_, key] = secrets(&mac);
    let encoded = code.strip_prefix("hsc1.").expect("a code");
    for secret in [&*token, &*key, &encoded[..40]] {
        for (place, bytes) in &places {
            let mut parts = bytes.windows(secret.len());
            let is_there = parts.any(|part| part == secret.as_bytes());
            assert!(!is_there, "{secret} is in {place}");
        }
    }
}

fn read(from: &mut impl Read, count: u8) -> Vec<u8> {
    let mut bytes = vec![0; count.into()];
    from.read_exact(&mut bytes).expect("read");
    bytes
}

/// Programs that provide a proxy tell people to set `ALL_PROXY` to a SOCKS one.
#[test]
fn a_hub_on_another_computer_is_reached_through_the_proxy_of_the_shell() {
    let proxy = TcpListener::bind("127.0.0.1:0").expect("bind");
    let address = proxy.local_addr().expect("an address");
    let (tell, asked_for) = mpsc::channel();
    thread::spawn(move || {
        let (mut client, _) = proxy.accept().expect("accept");
        // The version, and how many ways to log in follow.
        let ways = read(&mut client, 2)[1];
        read(&mut client, ways);
        client.write_all(&[5, 0]).expect("no login");
        // The version, connect, nothing, that a name follows, and its length.
        let length = read(&mut client, 5)[4];
        tell.send(read(&mut client, length)).expect("send");
    });

    let mac = Home::new();
    let token = TestHub::start().first_token("mac");
    let elsewhere = json!({ "url": "https://hub.example.com", "name": "mac", "token": token });
    let output = mac
        .command(&["hub", "connect", &code(&elsewhere)])
        .env("ALL_PROXY", format!("socks5h://{address}"))
        .env_remove("NO_PROXY")
        .env_remove("no_proxy")
        .output()
        .expect("run herdr-scrum");
    assert!(!output.status.success(), "{output:?}");
    // PATIENCE only keeps a proxy thread that never gets this far from hanging the test.
    let name = asked_for.recv_timeout(PATIENCE);
    assert_eq!(name.as_deref(), Ok(&b"hub.example.com"[..]), "{output:?}");
}

/// The boards come first, and what the hub does not say has to wait for the next minute.
#[test]
fn a_hub_that_does_not_answer_holds_up_no_board() {
    let hub = TestHub::start();
    let mac = Home::new();
    connect(&mac, &hub, "mac");
    mac.ok(&["watch", "install"]);
    // The hub answers only after the five seconds that a step gives it. A step that waited on
    // would get the answer and not say that the hub did not answer in time.
    hub.set_slow("machines.checkIn", Duration::from_secs(15));

    let output = mac.tick();
    hub.set_slow("machines.checkIn", Duration::ZERO);
    assert!(output.status.success(), "{output:?}");
    assert!(stdout(&output).starts_with("[demo] standup: s1 · ship"));
    let says = stderr(&output);
    assert!(
        says.contains("hub: the hub did not answer in time"),
        "{says}"
    );

    let last = &mac.status()["last_run"];
    assert_eq!(last["result"], "ok");
    let shown = mac.ok(&["watch", "status"]);
    assert!(shown.contains("hub:  WARNING the hub did not"), "{shown}");
    // The log has each reason once.
    hub.fail(Some(Fault::Text(200, "<html>")));
    assert!(stderr(&mac.tick()).contains("hub: what answers there is not a hub"));
    assert_eq!(stderr(&mac.tick()), "");

    hub.fail(None);
    mac.tick();
    assert_eq!(mac.status()["last_run"].get("hub_error"), None);
}

/// Whoever closes Herdr for the evening still has a computer that is there.
#[test]
fn the_timer_says_that_this_computer_is_online_without_herdr_as_well() {
    let hub = TestHub::start();
    let mac = Home::new();
    connect(&mac, &hub, "mac");
    mac.ok(&["watch", "install"]);
    write_script(
        mac.path("bin/herdr"),
        "#!/bin/sh\necho '{\"error\":{\"code\":\"server_not_running\",\"message\":\"\"}}' >&2\nexit 1\n",
    );
    let before = hub.requests().len();
    mac.tick();
    assert_eq!(mac.status()["last_run"]["result"], "herdr_not_running");
    assert_eq!(
        hub.requests()[before..],
        ["machines.checkIn", "machines.list", "messages.pending"]
    );
}

#[test]
fn an_item_only_goes_to_a_machine_that_the_hub_knows() {
    let hub = TestHub::start();
    let mac = Home::new();
    mac.ok(&["item", "new", "from before", "--machine", "old"]);
    connect(&mac, &hub, "mac");
    mac.ok(&["hub", "invite", "mini"]);

    let plan = mac.path("plan.json");
    fs::write(
        &plan,
        r#"{"goal":"ship","items":[{"title":"one","machine":"new"}]}"#,
    )
    .expect("plan");
    let plan = plan.display().to_string();
    for args in [
        &["item", "new", "work", "--machine", "new"][..],
        &["item", "edit", "S-1", "--machine", "new"],
        &["plan", "--from", &plan, "--mode", "append"],
        &["plan", "--from", &plan, "--mode", "append", "--dry-run"],
    ] {
        let says = refused(&mac, args);
        for part in [
            "no machine named new is registered with the hub; there are: mac, mini",
            "`hub invite new` on the first machine adds it",
        ] {
            assert!(says.contains(part), "{args:?}: {says}");
        }
    }

    // What was assigned before stays, and says what is wrong with it.
    mac.ok(&["item", "edit", "S-1", "--points", "2"]);
    let shown = mac.ok(&["item", "show", "S-1"]);
    assert!(
        shown.contains("\n  machine:     old (not registered)\n"),
        "{shown}"
    );
    mac.ok(&["item", "new", "here", "--machine", "mac"]);
    mac.ok(&["item", "new", "there", "--machine", "mini"]);
    let listed = mac.ok(&["item", "list"]);
    for part in ["old (not registered) ", "mac ", "mini "] {
        assert!(listed.contains(part), "{listed}");
    }
    let shown = mac.ok(&["item", "show", "S-3"]);
    assert!(shown.contains("mini (not connected yet)"), "{shown}");

    // Those of this computer are ready to be started here.
    for key in ["S-1", "S-2", "S-3"] {
        mac.ok(&["item", "move", key, "ready"]);
    }
    let ready = mac.ok(&["item", "list", "--ready", "--json"]);
    let ready: Value = serde_json::from_str(&ready).expect("json");
    let keys = ready.as_array().expect("items").iter();
    assert_eq!(keys.map(|item| &item["key"]).collect::<Vec<_>>(), ["S-2"]);
    for key in ["S-1", "S-3"] {
        let says = refused(&mac, &["item", "start", key, "--agent", "claude"]);
        assert!(says.contains("cannot be started here"), "{says}");
    }
    let started = mac
        .command(&["item", "start", "S-2", "--agent", "claude"])
        .env("FAKE_HERDR_LOG", mac.path("herdr.log"))
        .output()
        .expect("start");
    assert!(started.status.success(), "{started:?}");
    let shown = mac.ok(&["item", "show", "S-2", "--json"]);
    let shown: Value = serde_json::from_str(&shown).expect("json");
    assert_eq!(shown["item"]["status"], "in_progress");
    assert_eq!(shown["item"]["machine"], "mac");
}

#[test]
fn doctor_finds_what_is_wrong_with_the_connection() {
    let hub = TestHub::start();
    let mac = Home::new();
    connect(&mac, &hub, "mac");
    mac.ok(&["watch", "install"]);
    let about_hub = || -> String {
        let shown = mac.ok(&["doctor"]);
        let lines = shown.lines().filter(|line| line.starts_with("hub: "));
        lines.collect::<Vec<_>>().join("\n")
    };
    let url = hub.url();
    assert_eq!(
        about_hub(),
        format!("hub: OK ({url}; this computer is mac; protocol version 1)")
    );

    for (fault, says) in [
        (
            error("MACHINE_REVOKED", 401),
            "its token is wrong or was revoked",
        ),
        (
            error("PROTOCOL_UNSUPPORTED", 400),
            "this herdr-scrum is too old for the hub",
        ),
    ] {
        hub.fail(Some(fault));
        let shown = about_hub();
        assert!(shown.starts_with("hub: ERROR "), "{shown}");
        assert!(shown.contains(says) && shown.contains(&url), "{shown}");
    }
    hub.fail(None);

    for (seconds, says) in [
        (-450, "7m ahead of that"),
        (240, ""),
        (570, "9m behind that"),
    ] {
        hub.set_clock_ahead(SignedDuration::from_secs(seconds));
        let shown = about_hub();
        assert!(shown.starts_with("hub: OK "), "{shown}");
        assert_eq!(shown.contains("WARNING"), !says.is_empty(), "{shown}");
        assert!(shown.contains(says), "{shown}");
    }

    drop(hub);
    let shown = about_hub();
    assert!(shown.contains("ERROR the hub cannot be reached"), "{shown}");
}

/// A list of machines that the hub gave earlier says nothing about now when it does not answer.
#[test]
fn doctor_does_not_call_a_machine_unknown_when_the_hub_did_not_answer() {
    let hub = TestHub::start();
    let mac = Home::new();
    connect(&mac, &hub, "mac");
    mac.ok(&["watch", "install"]);
    mac.configure("[machines.ghost]\npriority = 1\n");
    let warning = "[machines.ghost]: WARNING the hub knows no machine with this name";
    let shown = mac.ok(&["doctor"]);
    assert!(shown.contains("hub: OK"), "{shown}");
    assert!(shown.contains(warning), "{shown}");

    drop(hub);
    let shown = mac.ok(&["doctor"]);
    assert!(shown.contains("hub: ERROR"), "{shown}");
    assert!(!shown.contains(warning), "{shown}");
}

#[test]
fn without_a_connection_everything_is_as_before() {
    let hub = TestHub::start();
    let mac = Home::new();
    mac.ok(&["watch", "install"]);
    let seen = |home: &Home| -> Vec<String> {
        home.tick();
        let mut status = home.status();
        status["last_run"]["at"] = Value::Null;
        let doctor = home.ok(&["doctor"]);
        assert!(!doctor.contains("hub"), "{doctor}");
        [
            home.ok(&["item", "list"]),
            home.ok(&["item", "show", "S-1"]),
            status.to_string(),
        ]
        .into()
    };
    mac.ok(&["item", "new", "work", "--machine", "any"]);
    let before = seen(&mac);
    assert!(before[1].contains("\n  machine:     any\n"), "{before:?}");
    assert!(!before[2].contains("hub"), "{before:?}");

    connect(&mac, &hub, "mac");
    mac.ok(&["hub", "disconnect"]);
    let requests = hub.requests();
    assert_eq!(seen(&mac), before);
    mac.ok(&["item", "new", "more", "--machine", "another"]);
    assert_eq!(hub_status(&mac), json!({ "connected": false }));
    for args in [&["hub", "invite", "mini"], &["hub", "revoke", "mini"]] {
        let says = refused(&mac, args);
        assert!(says.contains("is not connected to a hub"), "{says}");
    }
    assert_eq!(hub.requests(), requests);
}

#[test]
fn hub_commands_warn_when_the_config_cannot_be_read() {
    let hub = TestHub::start();
    let mac = Home::new();
    fs::write(mac.path("config/config.toml"), "[ui]\ntheem = \"dark\"\n")
        .expect("break the config");
    for args in [
        vec!["hub", "connect", hub.first_code("mac").as_str()],
        vec!["hub", "status"],
    ] {
        let output = mac.run(&args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("warning: parse "), "{args:?}: {stderr}");
        assert!(
            stderr.contains("continuing with built-in defaults"),
            "{args:?}: {stderr}"
        );
        assert!(
            stderr.contains(
                "dispatch, queued starts and Base Branch reporting are paused until config.toml \
                 is corrected"
            ),
            "{args:?}: {stderr}"
        );
    }
}
