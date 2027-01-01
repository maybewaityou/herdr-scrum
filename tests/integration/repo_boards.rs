//! Which board a command uses when nobody names one: that of the repository.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use serde_json::{Value, json};

use crate::common::*;

struct Home {
    root: tempfile::TempDir,
    state: PathBuf,
    config: PathBuf,
}

impl Home {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("tempdir");
        let (state, config) = (root.path().join("state"), root.path().join("config"));
        Self {
            root,
            state,
            config,
        }
    }

    fn path(&self, path: &str) -> PathBuf {
        self.root.path().join(path)
    }

    /// A Git repository in this directory.
    fn repo(&self, path: &str) -> PathBuf {
        let repo = self.path(path);
        fs::create_dir_all(&repo).expect("repository");
        git_init(&repo);
        repo
    }

    fn move_dir(&self, from: &str, to: &str) {
        let to = self.path(to);
        fs::create_dir_all(to.parent().expect("a parent")).expect("parent");
        fs::rename(self.path(from), to).expect("move the directory");
    }

    fn run(&self, cwd: &Path, args: &[&str]) -> Output {
        scrum(&self.state, &self.config, cwd, args)
    }

    fn json(&self, cwd: &Path, args: &[&str]) -> Value {
        scrum_json(&self.state, &self.config, cwd, args)
    }

    fn add(&self, cwd: &Path, title: &str) {
        self.json(cwd, &["item", "new", title, "--json"]);
    }

    fn titles(&self, cwd: &Path) -> Vec<String> {
        titles(&self.json(cwd, &["item", "list", "--json"]))
    }

    fn boards(&self) -> Vec<Value> {
        let boards = self.json(self.root.path(), &["boards", "--json"]);
        boards.as_array().expect("boards").clone()
    }

    /// The slug, name and directory of every board.
    fn places(&self) -> Vec<(String, String, PathBuf)> {
        let text = |value: &Value| value.as_str().expect("text").to_string();
        self.boards()
            .iter()
            .map(|board| {
                let repo = PathBuf::from(text(&board["repo_root"]));
                (text(&board["slug"]), text(&board["name"]), real(&repo))
            })
            .collect()
    }

    /// Set what an older version, or `restore`, may have recorded.
    fn set_repo_root(&self, slug: &str, repo_root: Option<&str>) {
        let db = rusqlite::Connection::open(self.state.join("scrum.db")).expect("database");
        let changed = db
            .execute(
                "UPDATE board SET repo_root = ?1 WHERE slug = ?2",
                (repo_root, slug),
            )
            .expect("update");
        assert_eq!(changed, 1, "no board {slug}");
    }
}

fn titles(items: &Value) -> Vec<String> {
    let title = |item: &Value| item["title"].as_str().expect("title").to_string();
    items.as_array().expect("items").iter().map(title).collect()
}

fn real(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn place(slug: &str, name: &str, repo: &Path) -> (String, String, PathBuf) {
    (slug.to_string(), name.to_string(), real(repo))
}

fn stderr(output: &Output) -> String {
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stderr.clone()).expect("utf-8")
}

#[test]
fn repositories_with_the_same_name_have_their_own_boards() {
    let home = Home::new();
    let [a, b, c] = ["a/api", "b/api", "c/api"].map(|path| home.repo(path));

    home.add(&a, "from a");
    home.add(&b, "from b");
    home.add(&c, "from c");

    let boards = [("api", &a), ("api-2", &b), ("api-3", &c)];
    assert_eq!(
        home.places(),
        boards.map(|(slug, repo)| place(slug, "api", repo))
    );
    for (repo, title) in [(&a, "from a"), (&b, "from b"), (&c, "from c")] {
        assert_eq!(home.titles(repo), [title]);
        // Also further down in the repository.
        let below = repo.join("src/deep");
        fs::create_dir_all(&below).expect("directory");
        assert_eq!(home.titles(&below), [title]);
    }
    // The brief sends the agent to the repository of its board.
    home.json(&b, &["item", "move", "S-1", "ready", "--json"]);
    let start = ["item", "start", "S-1", "--dry-run", "--json"];
    let prompt = home.json(&b, &start)["prompt"].to_string();
    assert!(prompt.contains(real(&b).to_str().unwrap()), "{prompt}");
}

/// Two boards with the same name would have the same workspace label.
#[test]
fn repositories_with_the_same_name_do_not_share_a_workspace() {
    let home = Home::new();
    let (herdr, log) = fake_herdr(home.root.path());
    let run = |cwd: &Path, args: &[&str]| {
        scrum_json_with_fake(&home.state, &home.config, cwd, &herdr, &log, None, args)
    };
    let start = |repo: &Path| {
        run(repo, &["item", "new", "work", "--json"]);
        run(repo, &["item", "move", "S-1", "ready", "--json"]);
        run(
            repo,
            &["item", "start", "S-1", "--agent", "claude", "--json"],
        )
    };
    start(&home.repo("a/api"));
    start(&home.repo("b/api"));

    let calls = fs::read_to_string(&log).expect("read fake herdr log");
    assert_eq!(calls.matches("workspace create").count(), 2, "{calls}");
}

#[test]
fn folders_with_chinese_names_have_their_own_boards() {
    let home = Home::new();
    let [one, two, other] = ["甲/我的项目", "乙/我的项目", "记账本"].map(|path| home.repo(path));
    for repo in [&one, &two, &other] {
        home.add(repo, &repo.display().to_string());
    }

    assert_eq!(
        home.places(),
        [
            place("default", "我的项目", &one),
            place("default-2", "我的项目", &two),
            place("default-3", "记账本", &other),
        ]
    );
    for repo in [&one, &two, &other] {
        assert_eq!(home.titles(repo), [repo.display().to_string()]);
    }
    let named = ["--board", "default-3", "item", "list", "--json"];
    let named = titles(&home.json(home.root.path(), &named));
    assert_eq!(named, [other.display().to_string()]);

    // Their slugs say nothing about their names, so this one has not moved here.
    fs::remove_dir_all(&one).expect("remove");
    let new = home.repo("日记");
    assert!(home.titles(&new).is_empty());
}

#[test]
fn boards_from_before_are_found_as_before() {
    let home = Home::new();
    let repo = home.repo("work/api");
    let other = home.repo("other/api");
    home.add(&repo, "old");

    // The path that was recorded leads through a symbolic link.
    let link = home.path("link");
    std::os::unix::fs::symlink(home.path("work"), &link).expect("symlink");
    home.set_repo_root("api", Some(link.join("api").to_str().unwrap()));
    assert_eq!(home.titles(&repo), ["old"]);
    assert_eq!(home.titles(&link.join("api")), ["old"]);
    assert!(home.titles(&other).is_empty());

    // Herdr reports the directory of a pane, which can be such a path as well.
    let notes = home.path("work/notes");
    fs::create_dir(&notes).expect("a plain directory");
    home.add(&notes, "note");
    let list = herdr_scrum()
        .args(["item", "list", "--json"])
        .current_dir(home.root.path())
        .env("HERDR_PLUGIN_STATE_DIR", &home.state)
        .env("HERDR_PLUGIN_CONFIG_DIR", &home.config)
        .env(
            "HERDR_PLUGIN_CONTEXT_JSON",
            json!({ "focused_pane_cwd": link.join("notes") }).to_string(),
        )
        .output()
        .expect("run herdr-scrum");
    let list = serde_json::from_slice(&list.stdout).expect("valid json");
    assert_eq!(titles(&list), ["note"]);

    // Without a path, or with one that means another place everywhere, the name counts.
    let elsewhere = home.repo("elsewhere");
    for unknown in [None, Some(""), Some(".")] {
        home.set_repo_root("api", unknown);
        assert_eq!(home.titles(&repo), ["old"], "{unknown:?}");
        assert_eq!(home.titles(&other), ["old"], "{unknown:?}");
        assert!(home.titles(&elsewhere).is_empty());
    }

    // `default_board` still goes before the repository.
    home.set_repo_root("api", Some(repo.to_str().unwrap()));
    write_config(&home.config, "default_board = \"api\"\n");
    assert_eq!(home.titles(&other), ["old"]);
    assert_eq!(home.boards().len(), 2, "{:?}", home.boards());
}

#[test]
fn a_worktree_uses_the_board_of_its_repository() {
    let home = Home::new();
    let repo = home.repo("work/api");
    let add_worktree = |path: &str| {
        let path = home.path(path);
        fs::create_dir_all(path.parent().unwrap()).expect("parent");
        git_run(
            &repo,
            &["worktree", "add", "--quiet", path.to_str().unwrap()],
        );
        path
    };
    let first = add_worktree("trees/1/api");
    let second = add_worktree("trees/2/scrum-api-s-1");

    // Another repository has the name of the worktree.
    home.add(&home.repo("other/scrum-api-s-1"), "other");
    // The repository's board was made in a worktree that has the same name.
    home.add(&first, "ours");
    for checkout in [&first, &repo, &second] {
        assert_eq!(home.titles(checkout), ["ours"], "{checkout:?}");
    }

    // Now it was made in the main checkout, which has moved since.
    home.set_repo_root("api", Some("/gone/api"));
    let moved = home.run(&second, &["item", "list"]);
    assert!(stderr(&moved).contains("moved from /gone/api"), "{moved:?}");
    let places = home.places();
    assert_eq!(places.len(), 2, "{places:?}");
    assert_eq!(places[1], place("api", "api", &repo));
}

#[test]
fn a_board_follows_its_repository() {
    let home = Home::new();
    home.add(&home.repo("work/a/api"), "from a");
    home.add(&home.repo("work/b/api"), "from b");
    let was = real(&home.path("work/b/api"));

    // Both have moved, and the second one is opened first.
    home.move_dir("work", "projects");
    let (a, b) = (home.path("projects/a/api"), home.path("projects/b/api"));
    let list = home.run(&b, &["item", "list", "--json"]);
    let note = stderr(&list);
    assert_eq!(
        note,
        format!(
            "note: board api-2 follows its repository, which moved from {} to {}\n",
            was.display(),
            real(&b).display()
        )
    );
    // It is on stderr, and appears once.
    let items = serde_json::from_slice(&list.stdout).expect("valid json");
    assert_eq!(titles(&items), ["from b"]);
    assert_eq!(stderr(&home.run(&b, &["item", "list"])), "");

    assert_eq!(home.titles(&a), ["from a"]);
    let places = [place("api", "api", &a), place("api-2", "api", &b)];
    assert_eq!(home.places(), places);

    // A copy does not take the board along while the original is there.
    assert!(home.titles(&home.repo("copy/api")).is_empty());
    // Nor does a new repository get what was archived together with the old one.
    home.json(&a, &["boards", "archive", "--json"]);
    fs::remove_dir_all(&a).expect("remove");
    assert!(home.titles(&home.repo("new/api")).is_empty());
}

/// `--board` and `default_board` say which board to use, not where its repository is.
#[test]
fn a_board_that_was_chosen_follows_its_repository_too() {
    for by_default in [true, false] {
        let home = Home::new();
        home.add(&home.repo("a/api"), "work");
        home.add(&home.repo("web"), "other");
        let was = real(&home.path("a/api"));
        home.move_dir("a", "b");
        let (repo, web) = (home.path("b/api"), home.path("web"));
        let chosen: &[&str] = if by_default {
            write_config(&home.config, "default_board = \"api\"\n");
            &[]
        } else {
            &["--board", "api"]
        };
        let run = |cwd: &Path, args: &[&str]| home.run(cwd, &[chosen, args].concat());

        // It is used everywhere, but its repository is not in any of these.
        let namesake = home.repo("web/nested/API");
        for elsewhere in [&web, home.root.path(), &namesake] {
            let list = run(elsewhere, &["item", "list"]);
            assert_eq!(stderr(&list), "", "{elsewhere:?}");
            assert!(String::from_utf8_lossy(&list.stdout).contains("work"));
        }
        assert_eq!(home.places()[0], place("api", "api", &was));

        let note = format!(
            "note: board api follows its repository, which moved from {} to {}\n",
            was.display(),
            real(&repo).display()
        );
        let documents = ["requirements", "list"];
        assert_eq!(stderr(&run(&repo, &documents)), note);
        assert_eq!(stderr(&run(&repo, &documents)), "");
        assert_eq!(home.places()[0], place("api", "api", &repo));
        assert_eq!(home.boards()[0]["repo_missing"], false);
        // The choice still goes first.
        assert_eq!(stderr(&run(&web, &["item", "list"])), "");
        assert_eq!(home.places()[1], place("web", "web", &web));
    }
}

/// `foo.bar` and `foo-bar` have the same slug.
#[test]
fn a_repository_with_a_similar_name_has_not_moved() {
    let home = Home::new();
    home.add(&home.repo("a/foo.bar"), "old");
    let was = real(&home.path("a/foo.bar"));
    home.move_dir("a", "gone");
    fs::remove_dir_all(home.path("gone")).expect("remove");

    let new = home.repo("b/foo-bar");
    let list = home.run(&new, &["item", "list"]);
    assert_eq!(stderr(&list), "");
    assert_eq!(list.stdout, b"no items\n");
    assert_eq!(home.places(), [place("foo-bar", "foo.bar", &was)]);

    home.add(&new, "new");
    assert_eq!(home.places()[1], place("foo-bar-2", "foo-bar", &new));
    // The one with the very same name still has.
    assert_eq!(home.titles(&home.repo("c/foo.bar")), ["old"]);
}

/// The shortcut only opens the pane; nobody sees what it prints.
#[test]
fn the_board_says_that_it_followed_its_repository() {
    let home = Home::new();
    home.add(&home.repo("old/api"), "work");
    let was = real(&home.path("old/api"));
    home.move_dir("old", "new");
    let repo = home.path("new/api");
    let (herdr, log) = fake_herdr(home.root.path());

    let opened = scrum_with_fake(
        &home.state,
        &home.config,
        &repo,
        &herdr,
        &log,
        None,
        &["board", "--overlay"],
    );
    assert_eq!(stderr(&opened), "");
    assert_eq!(home.boards()[0]["repo_root"], was.to_str().unwrap());

    let mut board = herdr_scrum();
    board
        .arg("board")
        .current_dir(&repo)
        .env("HERDR_PLUGIN_STATE_DIR", &home.state)
        .env("HERDR_PLUGIN_CONFIG_DIR", &home.config)
        .env("HERDR_BIN_PATH", &herdr)
        .env("FAKE_HERDR_LOG", &log)
        .env_remove("HERDR_PLUGIN_CONTEXT_JSON")
        .env_remove("HERDR_PANE_ID");
    let screen = run_in_terminal(board, "q");
    // The rest of a long path may be cut off.
    let root = real(home.root.path());
    assert!(screen.contains(root.to_str().unwrap()), "{screen}");
    assert_eq!(home.places(), [place("api", "api", &repo)]);
}

#[test]
fn commands_that_only_read_leave_no_board_behind() {
    let home = Home::new();
    let empty = home.repo("empty/api");
    let new = home.repo("new/web");
    // An empty board to compare with.
    home.add(&empty, "x");
    let full = home.path("full.json");
    let full = full.to_str().unwrap();
    home.json(&empty, &["backup", "--out", full, "--json"]);
    home.json(&empty, &["item", "archive", "S-1", "--json"]);
    home.json(&empty, &["boards", "rename", "web", "--json"]);
    let before = home.boards();

    let plan = home.path("plan.md");
    fs::write(&plan, "- [ ] one\n").expect("plan");
    let sprint = home.path("sprint.json");
    fs::write(&sprint, r#"{"goal":"g","items":[{"title":"one"}]}"#).expect("sprint");
    let (plan, sprint) = (plan.to_str().unwrap(), sprint.to_str().unwrap());
    let commands: [&[&str]; 27] = [
        &["item", "list"],
        &["item", "list", "--json"],
        &["item", "list", "--ready"],
        &["item", "show", "S-9"],
        &["item", "review", "show", "S-9"],
        &["item", "finalize", "show", "S-9"],
        &["sprint", "current"],
        &["sprint", "current", "--json"],
        &["sprint", "review", "--print"],
        &["standup"],
        &["report", "snapshot"],
        &["report", "burndown"],
        &["report", "velocity"],
        &["report", "aging"],
        &["report", "impediments"],
        &["retro", "actions"],
        &["follow-up", "list"],
        &["follow-up", "list", "--json"],
        &["requirements", "list"],
        &["boards", "goal", "show"],
        &["export", "--format", "csv"],
        &["item", "start", "S-9", "--dry-run"],
        &["item", "estimate", "S-9"],
        &["retro", "write", "--draft"],
        &["badges"],
        &["import", "markdown", "--from", plan, "--dry-run"],
        &["plan", "--from", sprint, "--dry-run"],
    ];
    let database = home.state.join("scrum.db");
    let content = fs::read(&database).expect("database");
    let first_use = home.path("first-use");
    for command in commands {
        let places = [
            (&empty, &home.state),
            (&new, &home.state),
            (&new, &first_use),
        ];
        let [there, here, at_first] = places.map(|(repo, state)| {
            let output = scrum(state, &home.config, repo, command);
            let text = |bytes: &[u8]| {
                let text = String::from_utf8(bytes.to_vec()).expect("utf-8");
                // The board and its directory differ, of course.
                let text = text
                    .replace(real(repo).to_str().unwrap(), "<repo>")
                    .replace("board api", "board web")
                    .replace("· api", "· web")
                    .replace("\"api\"", "\"web\"");
                // `standup` looks back from now, and the next second may have begun
                // since the last run.
                let Some((before, since)) = text.split_once("\nSince: ") else {
                    return text;
                };
                let (_, after) = since.split_once('\n').expect("the end of the line");
                format!("{before}\nSince: <a day ago>\n{after}")
            };
            (
                output.status.code(),
                text(&output.stdout),
                text(&output.stderr),
            )
        });
        assert_eq!(here, there, "{command:?}");
        assert_eq!(at_first, there, "{command:?}");
        assert!(!first_use.exists(), "{command:?} made a database");
    }
    let backup = home.path("backup.json");
    let backup = backup.to_str().unwrap();
    for command in [
        &["export", "--format", "json"][..],
        &["backup", "--out", backup, "--json"],
        &["boards"],
        &["boards", "--json"],
        &["doctor"],
        &["restore", "--from", full, "--as-slug", "copy", "--dry-run"],
    ] {
        for state in [&home.state, &first_use] {
            let output = scrum(state, &home.config, &new, command);
            assert!(output.status.success(), "{command:?}: {output:?}");
        }
        assert!(!first_use.exists(), "{command:?} made a database");
    }
    assert_eq!(home.boards(), before);
    assert!(fs::read(&database).expect("database") == content, "written");

    // It says which board the repository would get.
    let same_name = home.repo("other/api");
    let current = home.run(&same_name, &["sprint", "current"]);
    let current = String::from_utf8(current.stdout).expect("utf-8");
    assert_eq!(current, "no active sprint on board api-2\n");
    home.add(&same_name, "y");
    assert_eq!(home.places()[1], place("api-2", "api", &same_name));
}

#[test]
fn a_missing_repository_is_pointed_out() {
    let home = Home::new();
    for path in ["here", "gone", "retired"] {
        home.add(&home.repo(path), "x");
    }
    home.json(&home.path("retired"), &["boards", "archive", "--json"]);
    let gone = real(&home.path("gone"));
    for path in ["gone", "retired"] {
        fs::remove_dir_all(home.path(path)).expect("remove");
    }
    let print = |args: &[&str]| {
        let output = home.run(home.root.path(), args);
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).expect("utf-8")
    };

    let missing: Vec<_> = home
        .boards()
        .iter()
        .map(|board| board["repo_missing"].clone())
        .collect();
    assert_eq!(missing, [json!(false), json!(true)]);
    let listed = print(&["boards"]);
    assert_eq!(listed.matches("(missing)").count(), 1, "{listed}");
    let line = format!("{} (missing)\n", gone.display());
    assert!(listed.contains(&line), "{listed}");
    assert!(print(&["boards", "--archived"]).contains("(missing)"));

    let doctor = print(&["doctor"]);
    assert_eq!(doctor.matches("no longer exists").count(), 1, "{doctor}");
    let line = format!("board gone: WARNING {} no longer exists", gone.display());
    assert!(doctor.contains(&line), "{doctor}");
    assert!(
        doctor.contains("run `herdr-scrum item list --sprint current` where it is now"),
        "{doctor}"
    );
}
