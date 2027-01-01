//! `config list` and `config template`: what can be set, what is set, and nothing is changed.

use std::fs;
use std::path::PathBuf;
use std::process::Output;

use serde_json::{Value, json};
use unicode_width::UnicodeWidthStr;

use crate::common::{scrum, scrum_json, write_config};

const TEMPLATE: &str = include_str!("../../src/service/config_template.toml");

/// A computer where herdr-scrum has never run.
struct Computer(tempfile::TempDir);

impl Computer {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("tempdir");
        fs::create_dir(root.path().join("demo")).expect("project");
        Self(root)
    }

    fn with(config: &str) -> Self {
        let computer = Self::new();
        write_config(&computer.path("config"), config);
        computer
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    fn run(&self, args: &[&str]) -> Output {
        scrum(
            &self.path("state"),
            &self.path("config"),
            &self.path("demo"),
            args,
        )
    }

    /// What a command prints that succeeds without a word on the standard error.
    fn ok(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        assert_eq!(text(&output.stderr), "", "{args:?}");
        text(&output.stdout)
    }

    fn json(&self, args: &[&str]) -> Value {
        serde_json::from_str(&self.ok(args)).expect("JSON")
    }

    /// The setting that `args` list as JSON, if it is only one.
    fn setting(&self, args: &[&str]) -> Value {
        let mut listed = self.json(args);
        let settings = listed["settings"].as_array_mut().expect("settings");
        assert_eq!(settings.len(), 1, "{args:?}");
        settings.remove(0)
    }

    /// Have a board `demo`, and with it a database.
    fn add_board(&self) {
        let [state, config, demo] = ["state", "config", "demo"].map(|name| self.path(name));
        scrum_json(&state, &config, &demo, &["item", "new", "first", "--json"]);
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).expect("UTF-8")
}

#[test]
fn the_template_is_what_a_new_file_starts_with() {
    // Also if there is a file that cannot be read.
    for computer in [Computer::new(), Computer::with("not = toml = at all")] {
        assert_eq!(computer.ok(&["config", "template"]), TEMPLATE);
        assert!(!computer.path("state").exists());
    }

    let printed = Computer::new().ok(&["config", "template"]);
    // A setting has no blank after the `#`, and prose has one.
    let settings = printed.lines().filter_map(|line| {
        let setting = line.strip_prefix('#')?;
        (!setting.starts_with(' ')).then(|| format!("{setting}\n"))
    });
    let computer = Computer::with(&settings.collect::<String>());
    let mode = computer.setting(&["config", "list", "workspace_mode", "--json"]);
    assert_eq!(mode["value"], "worktree");
    assert_eq!(mode["source"], "config.toml");
}

#[test]
fn without_a_file_every_setting_has_its_default_and_nothing_is_created() {
    let computer = Computer::new();
    let listed = computer.json(&["config", "list", "--json"]);
    assert_eq!(listed["exists"], false);
    assert_eq!(listed["error"], Value::Null);
    assert_eq!(listed["board"], Value::Null);
    let file = computer.path("config/config.toml");
    assert_eq!(listed["config"], file.display().to_string());
    let settings = listed["settings"].as_array().expect("settings");
    assert!(settings.len() > 60, "only {}", settings.len());
    for setting in settings {
        let is_named = setting["name"].as_str().expect("a name").contains('<');
        let source = if is_named {
            Value::Null
        } else {
            json!("default")
        };
        assert_eq!(setting["source"], source, "{setting}");
        if !is_named {
            assert_eq!(setting["value"], setting["default"], "{setting}");
        }
    }

    let printed = computer.ok(&["config", "list"]);
    assert!(printed.contains("There is no such file"), "{printed}");
    for name in ["state", "config"] {
        assert!(!computer.path(name).exists(), "{name}");
    }
}

#[test]
fn a_value_says_where_it_is_from() {
    let computer = Computer::with(
        "[review]\nauto_done = true\nmax_rework = 4\n\
         [boards.demo.review]\nmax_rework = 1\n[boards.demo.finalize]\nagent = \"\"\n",
    );
    let of_all = |name: &str| {
        let setting = computer.setting(&["config", "list", name, "--json"]);
        (setting["value"].clone(), setting["source"].clone())
    };
    assert_eq!(of_all("review.auto"), (json!(false), json!("default")));
    assert_eq!(
        of_all("review.auto_done"),
        (json!(true), json!("config.toml"))
    );
    assert_eq!(
        of_all("review.max_rework"),
        (json!(4), json!("config.toml"))
    );
    // The database is only there for a board.
    assert!(!computer.path("state").exists());
    let output = computer.run(&["--board", "demo", "config", "list"]);
    assert!(!output.status.success());
    assert!(text(&output.stderr).contains("board not found: demo"));
    assert!(!computer.path("state").exists());

    computer.add_board();
    // By its slug and by its number.
    for board in ["demo", "1"] {
        let listed = computer.json(&["--board", board, "config", "list", "--json"]);
        assert_eq!(listed["board"], "demo");
        let settings = listed["settings"].as_array().expect("settings");
        let found = |name: &str| {
            let mut settings = settings.iter();
            let setting = settings.find(|it| it["name"] == name).expect(name);
            ["value", "source", "written"].map(|field| setting[field].clone())
        };
        let rework = [json!(1), json!("[boards.demo]"), Value::Null];
        assert_eq!(found("[review] max_rework"), rework);
        let done = [json!(true), json!("config.toml"), Value::Null];
        assert_eq!(found("[review] auto_done"), done);
        let agent = [Value::Null, json!("[boards.demo]"), json!("")];
        assert_eq!(found("[finalize] agent"), agent);
    }

    let printed = computer.ok(&["--board", "demo", "config", "list", "review.max_rework"]);
    let lines: Vec<&str> = printed.lines().skip(1).collect();
    assert_eq!(
        lines,
        [
            "The settings as they are for the board demo.",
            "",
            "[review] max_rework",
            "  How often in a row Automatic Review may return an item",
            "  Values: 0 or more · Default: 2",
            "  Now: 1 ([boards.demo])",
        ]
    );
}

#[test]
fn a_file_that_cannot_be_read_leaves_the_defaults() {
    let computer = Computer::with("[ui]\nlocale = \"zh\"\n[review]\nauto = true\nautoo = true\n");
    let output = computer.run(&["config", "list"]);
    assert!(!output.status.success());
    let (stdout, stderr) = (text(&output.stdout), text(&output.stderr));
    for expected in [
        "There is a mistake in line 5, so only the defaults are known: `[review]` has no",
        "\n[review] auto\n",
        "  Values: true or false · Default: false\n",
        "    [keys] edit = \"e\" (default)\n",
    ] {
        assert!(stdout.contains(expected), "no {expected:?} in: {stdout}");
    }
    assert!(!stdout.contains("Now:"), "{stdout}");
    assert!(stderr.contains("line 5"), "{stderr}");
    assert!(!stderr.contains("warning"), "{stderr}");

    // The board does not matter then, and neither does its database.
    let output = computer.run(&["--board", "demo", "config", "list", "review.auto", "--json"]);
    assert!(!output.status.success());
    let listed: Value = serde_json::from_slice(&output.stdout).expect("JSON");
    assert_eq!(listed["error"]["line"], 5);
    assert_eq!(
        listed["error"]["message"],
        "`[review]` has no setting `autoo`"
    );
    let setting = &listed["settings"][0];
    assert_eq!(setting["default"], false);
    assert_eq!(setting["values"], "true or false");
    assert_eq!(setting["source"], Value::Null);
    assert!(!computer.path("state").exists());

    // No line is to blame for this one.
    fs::write(computer.path("config/config.toml"), b"[ui]\n# \xff\n").expect("write");
    let output = computer.run(&["config", "list", "ui.theme"]);
    assert!(!output.status.success());
    let stdout = text(&output.stdout);
    assert!(
        stdout.contains("\nThis file cannot be read, so only"),
        "{stdout}"
    );
}

#[test]
fn a_name_that_is_no_setting_is_refused() {
    let computer = Computer::with("[machines.mini]\nalias = \"Mac mini\"\n");
    for (name, says) in [
        ("theme", "did you mean `ui.theme`?"),
        (
            "machines.vps",
            "config.toml sets nothing for `machines.vps`",
        ),
    ] {
        for format in [&[][..], &["--json"]] {
            let output = computer.run(&[&["config", "list", name], format].concat());
            assert!(!output.status.success(), "{name}");
            assert_eq!(text(&output.stdout), "", "{name}");
            let stderr = text(&output.stderr);
            assert!(stderr.contains(says), "{stderr}");
        }
    }
    let machines = computer.ok(&["config", "list", "machines"]);
    assert!(
        machines.contains("[machines.<name>] priority\n"),
        "{machines}"
    );
    let set = "  Now:\n    [machines.mini] alias = \"Mac mini\" (config.toml)\n";
    assert!(machines.contains(set), "{machines}");
}

/// The descriptions are in the language of the board. What programs go by is not.
#[test]
fn the_list_is_in_the_language_of_the_board() {
    let chinese = Computer::with("[ui]\nlocale = \"zh\"\n");
    let printed = chinese.ok(&["config", "list", "review.auto_done"]);
    let lines: Vec<&str> = printed.lines().skip(1).collect();
    assert_eq!(
        lines,
        [
            "对所有看板有效的设置。",
            "",
            "[review] auto_done",
            "  审核者批准的工作项是否自动接受",
            "  可以是：true 或 false · 默认：false",
            "  现在：false (默认)",
        ]
    );

    let args = ["config", "list", "--json"];
    let [chinese, english] = [&chinese, &Computer::new()].map(|computer| computer.json(&args));
    let without_words = |listed: &Value| -> Vec<Value> {
        let settings = listed["settings"].as_array().expect("settings").iter();
        let settings = settings.filter(|setting| setting["name"] != "[ui] locale");
        let words = ["description", "values", "default_text"];
        let without_words = settings.map(|setting| {
            let mut setting = setting.clone();
            for field in words {
                let text = setting.as_object_mut().expect("fields").remove(field);
                assert!(text.is_some(), "{field} of {setting}");
            }
            setting
        });
        without_words.collect()
    };
    assert_eq!(without_words(&chinese), without_words(&english));
}

#[test]
fn the_list_fits_a_narrow_terminal_and_shows_values_as_they_are() {
    for locale in ["en", "zh"] {
        let computer = Computer::with(&format!("[ui]\nlocale = \"{locale}\"\n"));
        let printed = computer.ok(&["config", "list"]);
        // The first line is the path.
        for line in printed.lines().skip(1) {
            assert!(line.width() <= 80, "{} columns: {line}", line.width());
        }
    }

    let command = "sh -c 'notify \"$1\"' --urgent --icon /usr/share/icons/a-long-name.png";
    let computer = Computer::with(&format!(
        "[agent_args]\ncodex = [\"--sandbox\", \"danger-full-access\", \"-c\", \"effort=high\"]\n\
         [notifications]\ncommand = '''{command}'''\n\
         [dod]\nitems = [{{ text = \"Tests\", check = \"cargo test | tail\" }}]\n"
    ));
    let setting = computer.setting(&["config", "list", "notifications.command", "--json"]);
    assert_eq!(setting["value"], command);
    let printed = computer.ok(&["config", "list", "notifications.command"]);
    assert!(printed.contains(command), "{printed}");
    let printed = computer.ok(&["config", "list", "agent_args"]);
    let list = "    [agent_args] codex = [\n      \"--sandbox\",\n      \"danger-full-access\",\n      \
                \"-c\",\n      \"effort=high\",\n    ] (config.toml)\n";
    assert!(printed.contains(list), "{printed}");
    let printed = computer.ok(&["config", "list", "dod.items"]);
    let items = "  Now: [{ text = \"Tests\", check = \"cargo test | tail\" }] (config.toml)\n";
    assert!(printed.contains(items), "{printed}");
}
