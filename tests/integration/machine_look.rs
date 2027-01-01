//! `hub machine`: the alias and the colour of a machine, in the settings of the main machine.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

use serde_json::json;

use crate::joined_boards::{Machines, json_of, refused};
use crate::test_hub::TestHub;
use crate::watch::Home;

/// The computer `mac`, whose hub also knows `mini`.
fn mac() -> (TestHub, Home) {
    let hub = TestHub::start();
    let mac = Home::new();
    mac.ok(&["hub", "connect", &hub.first_code("mac")]);
    mac.ok(&["hub", "invite", "mini"]);
    (hub, mac)
}

fn config(home: &Home) -> PathBuf {
    home.path("config/config.toml")
}

fn text(home: &Home) -> String {
    fs::read_to_string(config(home)).unwrap_or_default()
}

#[test]
fn a_machine_gets_an_alias_and_a_color_and_loses_them_again() {
    let (_hub, mac) = mac();
    let own = text(&mac);
    let look = mac.ok(&["hub", "machine", "mini"]);
    assert_eq!(look, "mini\n  alias: none\n  color: automatic\n");
    // Looking changes nothing.
    assert_eq!(text(&mac), own);

    // It is in the dotfiles, and there is more in it.
    let dotfiles = mac.path("dotfiles.toml");
    let before = "# mine\n\n[machines.mini]   # cellar\npriority = 2\n\n[ui]\nlocale = \"zh\"";
    fs::write(&dotfiles, before).expect("write");
    fs::remove_file(config(&mac)).expect("only a link is there");
    symlink(&dotfiles, config(&mac)).expect("link");
    let set = ["hub", "machine", "mini", "--alias", "Mac M6"];
    let look = mac.ok(&[&set[..], &["--color", "Violet"]].concat());
    assert_eq!(look, "mini\n  alias: Mac M6\n  color: violet\n");
    let with = "priority = 2\nalias = \"Mac M6\"\ncolor = \"violet\"\n";
    assert_eq!(text(&mac), before.replace("priority = 2\n", with));
    assert!(config(&mac).is_symlink());
    assert!(mac.ok(&["hub", "status"]).contains("mini (Mac M6)"));

    let json = json_of(&mac, &["hub", "machine", "mini", "--json"]);
    let expected = json!({
        "name": "mini",
        "alias": "Mac M6",
        "color": "violet",
        "main_machine": null,
        "changed": false,
    });
    assert_eq!(json, expected);
    let clear = ["hub", "machine", "mini", "--clear-alias", "--clear-color"];
    let json = json_of(&mac, &[&clear[..], &["--json"]].concat());
    assert_eq!(
        (&json["alias"], &json["color"], &json["changed"]),
        (&json!(null), &json!(null), &json!(true))
    );
    assert_eq!(text(&mac), before);
}

#[test]
fn what_is_wrong_is_refused_and_not_written() {
    let (_hub, mac) = mac();
    mac.configure("[machines.mac]\nalias = \"M4\"\n");
    let before = text(&mac);
    for (args, why) in [
        (
            &["M4", "--alias", "M6"][..],
            "there is no machine M4; there are: mac (M4), mini",
        ),
        (&["nobody"], "there are: mac (M4), mini"),
        (&["mini", "--alias", "M4"], "already the alias of mac"),
        (&["mini", "--alias", "mac"], "the name of another machine"),
        (&["mini", "--alias", ""], "--clear-alias removes it"),
        (
            &["mini", "--alias", "a\tb"],
            "machine mini: alias must not contain control characters",
        ),
        (
            &["mini", "--color", "red"],
            "machine mini: color must be one of cyan,",
        ),
        (
            &["mini", "--alias", "M6", "--clear-alias"],
            "cannot be used with",
        ),
    ] {
        let error = refused(&mac, &[&["hub", "machine"], args].concat());
        assert!(error.contains(why), "{args:?}: {error}");
        assert_eq!(text(&mac), before);
    }

    mac.configure("[machines.mac]\nalais = \"M4\"\n");
    let broken = text(&mac);
    let error = refused(&mac, &["hub", "machine", "mini", "--alias", "M6"]);
    assert!(error.contains("nothing was written"), "{error}");
    assert!(
        error.contains("`[machines.mac]` has no setting `alais`"),
        "{error}"
    );
    assert_eq!(text(&mac), broken);
}

/// Its own settings count for none of what the joined board shows.
#[test]
fn a_computer_that_has_joined_sends_the_human_to_the_main_machine() {
    let (machines, _live) = Machines::joined();
    let mini = &machines.mini;
    let before = text(mini);
    let set = ["hub", "machine", "mini", "--alias", "M6"];
    let elsewhere = mini.path("");
    for (dir, board) in [
        (mini.path("demo"), &[][..]),
        (elsewhere, &["--board", "demo"]),
    ] {
        let mut command = mini.command(&[&set[..], board].concat());
        let output = command.current_dir(&dir).output().expect("run");
        assert!(!output.status.success(), "{output:?}");
        let error = String::from_utf8(output.stderr).expect("utf-8");
        assert!(
            error.contains("set on the main machine; for board demo, run this on mac"),
            "{error}"
        );
        assert_eq!(text(mini), before);
    }
    let json = json_of(mini, &["hub", "machine", "mini", "--json"]);
    assert_eq!(json["main_machine"], "mac");

    // On the main machine it works.
    machines.mac.ok(&set);
    assert!(text(&machines.mac).ends_with("[machines.mini]\nalias = \"M6\"\n"));
}

/// How a machine is shown on a joined board comes from the copy, so a mistake in this computer's
/// own settings does not keep the human from reading it.
#[test]
fn looking_at_a_machine_on_a_joined_board_does_not_need_the_local_settings() {
    let machines = Machines::new();
    machines
        .mac
        .configure("[machines.mini]\nalias = \"Mac M6\"\ncolor = \"violet\"\n");
    let _live = machines.join_in(&machines.mini.path("demo"));
    let mini = &machines.mini;
    fs::write(config(mini), "[ui]\ntheem = \"dark\"\n").expect("break local config");

    let look = mini.ok(&["hub", "machine", "mini"]);
    assert_eq!(
        look,
        "mini\n  alias: Mac M6\n  color: violet\n  both are set on the main machine mac\n"
    );
    let json = json_of(mini, &["hub", "machine", "mini", "--json"]);
    assert_eq!(
        json,
        json!({
            "name": "mini",
            "alias": "Mac M6",
            "color": "violet",
            "main_machine": "mac",
            "changed": false,
        })
    );
}

#[test]
fn clearing_the_last_setting_of_a_machine_written_with_dots_succeeds() {
    let home = Home::new();
    fs::write(
        config(&home),
        "machines.mini.alias = \"M6\"\nmachines.mini.color = \"violet\"\n\
         [ui]\nlocale = \"zh\"\n",
    )
    .expect("write");
    let shown = home.ok(&["hub", "machine", "mini", "--clear-alias", "--clear-color"]);
    assert_eq!(shown, "mini\n  alias: none\n  color: automatic\n");
    assert_eq!(text(&home), "[ui]\nlocale = \"zh\"\n");
}
