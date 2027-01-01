//! Items that somebody has worked on before they are started again: on this computer, and what the
//! main machine sends to another one. What that does with it is in [`crate::received`].

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::common::{git, git_run};
use crate::dispatching::{Machines, payload};

const BRANCH: &str = "scrum/demo/s-1";
const SAVED: &str = "refs/scrum/saved/s-1";

/// The computer of the main machine, whose board works in the main checkout.
struct Mac {
    machines: Machines,
    repo: PathBuf,
}

impl Mac {
    fn new() -> Self {
        let machines = Machines::new();
        let repo = machines.mac.path("demo");
        fs::write(repo.join("code"), "as it was\n").expect("write");
        git(&repo, &["add", "code"]);
        git(&repo, &["commit", "--quiet", "-m", "code"]);
        machines.mac.has_workspace_in(&repo);
        Self { machines, repo }
    }

    /// Have the branch of S-1 checked out where somebody has worked on it.
    fn worktree(&self) -> PathBuf {
        let path = self.machines.mac.path("worktree");
        let add = ["worktree", "add", "--quiet", "-B", BRANCH];
        git_run(&self.repo, &[&add[..], &[utf8(&path)]].concat());
        path
    }

    /// Have the changes to `code` kept as they are once they have come back from another machine:
    /// a commit on top of `parent`, which is not on any branch.
    fn save(&self, code: &str, parent: &str) -> String {
        let path = self.machines.mac.path("another");
        let add = ["worktree", "add", "--quiet", "--detach"];
        git_run(&self.repo, &[&add[..], &[utf8(&path), parent]].concat());
        fs::write(path.join("code"), code).expect("write");
        fs::write(path.join("new"), "new\n").expect("write");
        git(&path, &["add", "--all"]);
        let tree = git(&path, &["write-tree"]);
        let commit = ["commit-tree", &tree, "-p", parent, "-m", "not committed"];
        let commit = git(&path, &commit);
        git_run(&self.repo, &["update-ref", SAVED, &commit]);
        git_run(&self.repo, &["worktree", "remove", "--force", utf8(&path)]);
        commit
    }

    fn start(&self) -> (Value, String) {
        let started = self
            .machines
            .start_here(&["item", "start", "S-1", "--json"]);
        let started: Value = serde_json::from_str(&started).expect("json");
        let brief = started["prompt"].as_str().expect("a brief").to_string();
        (started, brief)
    }

    /// The agent has exited, and the human puts the item back.
    fn back_to_ready(&self) {
        self.machines.mac.ok(&["item", "unlink", "S-1"]);
        self.machines.mac.ok(&["item", "move", "S-1", "ready"]);
    }
}

fn utf8(path: &Path) -> &str {
    path.to_str().expect("UTF-8")
}

fn commit(worktree: &Path, name: &str) -> String {
    fs::write(worktree.join(name), name).expect("write");
    git(worktree, &["add", name]);
    git(worktree, &["commit", "--quiet", "-m", name]);
    git(worktree, &["rev-parse", "HEAD"])
}

fn code(worktree: &Path) -> String {
    fs::read_to_string(worktree.join("code")).expect("read")
}

/// Without any, everything is as if nobody had ever thought of it.
#[test]
fn saved_changes_come_back_into_the_worktree_if_they_belong_to_the_branch() {
    let mac = Mac::new();
    let (started, brief) = mac.start();
    assert_eq!(started["workspace_mode"], "shared");
    assert_eq!(started["earlier_work"], Value::Null);
    assert!(!brief.contains("Earlier work"), "{brief}");
    mac.back_to_ready();

    // Another machine has worked on it, and all of it has come back.
    let another = mac.worktree();
    let one = commit(&another, "one");
    git_run(&mac.repo, &["worktree", "remove", utf8(&another)]);
    mac.save("half done\n", &one);
    let dry_run = ["item", "start", "S-1", "--dry-run"];
    let planned = mac.machines.mac.ok(&dry_run);
    let goes_on =
        "earlier: S-1 goes on with the commits and the uncommitted changes on scrum/demo/s-1";
    assert!(planned.contains(goes_on), "{planned}");
    assert!(planned.contains("Earlier work"), "{planned}");

    let (started, brief) = mac.start();
    assert_eq!(started["workspace_mode"], "worktree", "{started}");
    assert_eq!(started["warning"], Value::Null);
    let worktree = started["worktree_path"].as_str().expect("a worktree");
    let worktree = Path::new(worktree);
    assert_eq!(git(worktree, &["rev-parse", "HEAD"]), one);
    assert_eq!(code(worktree), "half done\n");
    assert_eq!(git(worktree, &["diff", "--name-only"]), "code");
    assert_eq!(git(worktree, &["diff", "--name-only", "--staged"]), "");
    assert!(worktree.join("new").exists());
    for part in [
        "on this computer.",
        "`git log main..HEAD`",
        "still uncommitted",
    ] {
        assert!(brief.contains(part), "{part}: {brief}");
    }

    // The next agent has done something else since, so what is saved is only mentioned.
    fs::write(worktree.join("code"), "nearly done\n").expect("write");
    let saved = mac.save("on another machine\n", &one);
    mac.back_to_ready();
    let (started, brief) = mac.start();
    assert_eq!(code(worktree), "nearly done\n");
    let warning = started["warning"].as_str().expect("a warning");
    assert!(
        warning.ends_with(&format!("it is kept at {SAVED}")),
        "{warning}"
    );
    assert!(
        brief.contains(&format!("`git diff HEAD {SAVED}`")),
        "{brief}"
    );
    assert_eq!(git(&mac.repo, &["rev-parse", SAVED]), saved);

    // It belongs to what the branch was before.
    git(worktree, &["add", "--all"]);
    commit(worktree, "two");
    mac.back_to_ready();
    let (started, brief) = mac.start();
    assert_eq!(git(worktree, &["status", "--porcelain"]), "");
    assert_eq!(started["warning"], Value::Null);
    assert!(!brief.contains("uncommitted"), "{brief}");
    assert!(!brief.contains(SAVED), "{brief}");
}

/// The board works in the main checkout, and that is already on the branch of the item.
#[test]
fn earlier_work_comes_back_into_the_main_checkout_when_it_is_on_the_item_branch() {
    let mac = Mac::new();
    let branch = mac.worktree();
    let one = commit(&branch, "one");
    git_run(&mac.repo, &["worktree", "remove", "--force", utf8(&branch)]);
    let saved = mac.save("half done\n", &one);
    git(&mac.repo, &["checkout", "-q", BRANCH]);

    let (started, brief) = mac.start();
    assert_eq!(started["workspace_mode"], "shared", "{started}");
    assert_eq!(started["worktree_path"], Value::Null);
    assert_eq!(
        started["earlier_work"],
        "S-1 goes on with the commits and the uncommitted changes on scrum/demo/s-1"
    );
    assert_eq!(code(&mac.repo), "half done\n");
    assert_eq!(git(&mac.repo, &["diff", "--name-only"]), "code");
    assert_eq!(git(&mac.repo, &["diff", "--name-only", "--staged"]), "");
    assert!(mac.repo.join("new").exists());
    assert_eq!(git(&mac.repo, &["rev-parse", SAVED]), saved);
    for part in [
        "on this computer.",
        "`git log main..HEAD`",
        "still uncommitted",
    ] {
        assert!(brief.contains(part), "{part}: {brief}");
    }
}

/// `mini` answers as a version does that has never heard of `continue`.
#[test]
fn a_machine_that_is_too_old_for_earlier_work_does_not_begin_from_scratch() {
    let mac = Mac::new();
    let machines = &mac.machines;
    let first = git(&mac.repo, &["rev-parse", "main"]);
    let worktree = mac.worktree();
    let one = commit(&worktree, "one");
    fs::write(worktree.join("code"), "half done\n").expect("write");
    // The Base Branch goes on in the meantime.
    machines.commit("newer");
    let status = git(&worktree, &["status", "--porcelain"]);

    let started = machines.mac.ok(&["item", "start", "S-1", "--on", "mini"]);
    let goes_on =
        "earlier:   S-1 goes on with the commits and the uncommitted changes on scrum/demo/s-1";
    assert!(started.contains(goes_on), "{started}");
    assert!(!started.contains("warning"), "{started}");
    let start = machines.start();
    let sent = payload(&start);
    assert_eq!(sent["format"], 2);
    assert_eq!(sent["base"], json!({ "branch": "main", "commit": first }));
    assert_eq!(sent["continue"]["from"], "mac");
    assert_eq!(sent["continue"]["commit"], one);
    let changes = sent["continue"]["changes"].as_str().expect("changes");
    let parent = git(&mac.repo, &["rev-parse", &format!("{changes}^@")]);
    assert_eq!(parent, one);
    // The Bundle has one reference, which is at the newest commit.
    let file = start.file.as_deref().expect("a bundle");
    let bundle = machines.mac.path("bundle");
    fs::write(&bundle, machines.hub.file("demo", file)).expect("write");
    let heads = git(&mac.repo, &["bundle", "list-heads", utf8(&bundle)]);
    assert_eq!(heads.lines().count(), 1, "{heads}");
    assert!(heads.starts_with(changes), "{heads}");
    // Nothing has changed here, and nothing is on the branch that was not before.
    assert_eq!(git(&worktree, &["status", "--porcelain"]), status);
    assert_eq!(git(&mac.repo, &["rev-parse", BRANCH]), one);

    machines.pick_up();
    let more = json!({ "message": start.id, "program_version": "0.3.0" });
    machines.answer_to(&start, "not_understood", &more);
    let why = "mini does not understand it; update `herdr-scrum` there";
    machines.has_failed("S-1", why);
    let short = |commit: &str| git(&mac.repo, &["rev-parse", "--short=7", commit]);
    let note = format!(
        "to mini from main at {}, with the earlier work up to {} and its uncommitted changes",
        short(&first),
        short(&one)
    );
    assert_eq!(machines.history("S-1", "dispatched"), [note]);

    // An item without any starts there as ever.
    machines.mac.ok(&["item", "start", "S-2", "--on", "mini"]);
    let start = machines.starts().pop().expect("a start");
    assert_eq!(payload(&start)["format"], 1);
    assert_eq!(payload(&start).get("continue"), None);
}

/// The second attempt goes on with the same, and what is only on the branch needs no `changes`.
#[test]
fn a_machine_that_lacks_commits_gets_all_of_the_earlier_work_once_more() {
    let mac = Mac::new();
    let machines = &mac.machines;
    let old = git(&machines.clone_at_mini(), &["rev-parse", "main"]);
    let worktree = mac.worktree();
    let one = commit(&worktree, "one");
    let saved = mac.save("on another machine\n", &one);
    machines.mac.ok(&["item", "start", "S-1", "--on", "mini"]);
    let first = machines.start();
    // The worktree has no changes of its own, so the saved ones go along.
    assert_eq!(payload(&first)["continue"]["changes"], saved);

    machines.pick_up();
    let lacks = json!({ "format": 1, "commits": [old], "dispatch": first.id });
    machines.answer("has", &lacks);
    machines.tick();
    let second = machines.starts().pop().expect("a start");
    assert_ne!(first.id, second.id);
    assert_eq!(payload(&first), payload(&second));
    let bundle = machines.mac.path("bundle");
    let file = second.file.as_deref().expect("a bundle");
    fs::write(&bundle, machines.hub.file("demo", file)).expect("write");
    let clone = machines.clone_at_mini();
    git(&clone, &["bundle", "unbundle", utf8(&bundle)]);
    assert_eq!(
        git(&clone, &["show", &format!("{saved}:code")]),
        "on another machine"
    );

    // Later nobody needs the changes any more.
    machines.mac.ok(&["item", "take-back", "S-1"]);
    git_run(&mac.repo, &["update-ref", "-d", SAVED]);
    machines.mac.ok(&["item", "start", "S-1", "--on", "mini"]);
    let third = machines.starts().pop().expect("a start");
    let work = json!({ "from": "mac", "commit": one, "changes": null });
    assert_eq!(payload(&third)["continue"], work);
}
