//! Without a Finalizer, an item is Done as soon as it is accepted, and the human merges its branch
//! some time later. What depends on it stays in the Start Queue until then.

use std::fs;

use serde_json::{Value, json};

use crate::auto_review::succeeded;
use crate::common::{git, git_run};
use crate::dispatch_queue::with_limits;
use crate::dispatching::{key, payload};
use crate::machine_choice::{outcomes, three_machines};
use crate::start_queue::{FINALIZE, ONE, Queue, WORKTREE};

const BRANCH: &str = "scrum/demo/s-1";
const WAITS: &str = "waits for the merge of scrum/demo/s-1 (S-1) into main";
const REMINDER: &str =
    "S-2 depends on work that is not in main as far as Git can tell: scrum/demo/s-1 (S-1)";

fn way_out(key: &str) -> String {
    format!(
        "after a squash or a cherry-pick, Git cannot tell that it is merged: \
         `herdr-scrum item start {key}` starts the item anyway"
    )
}

/// S-1 has a commit on a branch of its own.
fn worked_on(queue: &Queue) {
    queue.board.ok(&["item", "start", "S-1"]);
    let checkout = queue.checkout(1);
    fs::write(checkout.join("from-s-1"), "").expect("write");
    git(&checkout, &["add", "."]);
    git(&checkout, &["commit", "--quiet", "-m", "S-1"]);
    queue.board.report();
}

/// S-1 has been accepted, and S-2, which depends on it, was queued before that.
fn accepted() -> Queue {
    let queue = Queue::new(2, "");
    queue.depends(2, 1);
    queue.queue(&[2]);
    worked_on(&queue);
    let accepted = queue.board.ok(&["item", "move", "S-1", "done"]);
    assert!(!accepted.contains("its turn"), "{accepted}");
    queue
}

fn has_the_work(queue: &Queue) -> bool {
    queue.checkout(2).join("from-s-1").exists()
}

#[test]
fn an_item_waits_until_the_human_has_merged_what_it_builds_on() {
    for merge in ["--no-ff", "--ff-only"] {
        let queue = accepted();
        queue.everybody_syncs();
        assert_eq!(queue.statuses(), ["done", "ready"]);
        assert_eq!(queue.turns(), Vec::<String>::new());
        let shown = queue.board.ok(&["item", "show", "S-2"]);
        let expected = format!(
            "  start:       queued to start · {WAITS} (claude)\n               {}\n",
            way_out("S-2")
        );
        assert!(shown.contains(&expected), "{shown}");
        let queued = &queue.show(2)["queued_start"];
        assert_eq!(queued["waits_for"], json!([]));
        assert_eq!(
            queued["waits_for_merge"],
            json!([{ "item": "S-1", "branch": BRANCH, "base_branch": "main" }])
        );
        assert_eq!(
            (queue.your_turns(), queue.board.notifications()),
            (0, String::new())
        );

        let project = &queue.board.project;
        git(project, &["merge", "--quiet", "--no-edit", merge, BRANCH]);
        queue.everybody_syncs();
        assert_eq!(queue.turns(), ["S-2"], "{merge}");
        succeeded(queue.board.run_tab());
        assert_eq!(queue.statuses(), ["done", "in_progress"]);
        assert!(has_the_work(&queue), "{merge}");
        // Nobody had to be reminded of anything.
        let log = queue.board.ok(&["item", "show", "S-2"]);
        assert!(!log.contains("Git can"), "{log}");
    }
}

/// The Base Branch can be a remote-tracking branch or a tag: work merged there lets the item
/// that depends on it start, and work that is not there holds it back.
#[test]
fn an_item_waits_for_a_merge_into_a_remote_branch_or_tag_until_it_is_there() {
    for base in ["origin/main", "v1"] {
        let reference = match base {
            "origin/main" => "refs/remotes/origin/main",
            _ => "refs/tags/v1",
        };
        for merged in [false, true] {
            let queue = Queue::new(2, "");
            queue.depends(2, 1);
            worked_on(&queue);
            queue.queue(&[2]);
            let project = &queue.board.project;
            let main = git(project, &["rev-parse", "main"]);
            git_run(project, &["update-ref", reference, &main]);
            let config = format!("{WORKTREE}[boards.demo.worktree]\nbase_branch = \"{base}\"\n");
            queue.board.configure(&config);
            let work = git(project, &["rev-parse", BRANCH]);
            if merged {
                git_run(project, &["update-ref", reference, &work]);
            }
            queue.board.ok(&["item", "move", "S-1", "done"]);
            queue.everybody_syncs();

            if merged {
                assert_eq!(queue.turns(), ["S-2"], "{base}");
                succeeded(queue.board.run_tab());
                assert_eq!(queue.statuses(), ["done", "in_progress"], "{base}");
                assert!(has_the_work(&queue), "{base}");
                assert_eq!(queue.show(2)["item"]["base_branch"], base, "{base}");
            } else {
                assert_eq!(queue.statuses(), ["done", "ready"], "{base}");
                assert_eq!(queue.turns(), Vec::<String>::new(), "{base}");
                let wait = &queue.show(2)["queued_start"]["waits_for_merge"][0];
                assert_eq!(wait["item"], "S-1", "{base}");
                assert_eq!(wait["branch"], BRANCH, "{base}");
                assert_eq!(wait["base_branch"], base, "{base}");
                let shown = queue.board.ok(&["item", "show", "S-2"]);
                let waits = format!("waits for the merge of {BRANCH} (S-1) into {base}");
                assert!(shown.contains(&waits), "{base}: {shown}");
            }
        }
    }
}

/// S-2 and S-3 are only queued once S-1 is Done, and S-4 waits for nothing.
#[test]
fn an_item_that_is_queued_later_waits_for_the_merge_and_lets_others_pass() {
    let queue = Queue::new(4, ONE);
    queue.depends(2, 1);
    queue.depends(3, 1);
    worked_on(&queue);
    queue.board.ok(&["item", "move", "S-1", "done"]);

    let start = ["item", "start", "S-2", "--queue"];
    let dry_run = queue.board.ok(&[&start[..], &["--dry-run"]].concat());
    let says = format!("S-2: queued to start · {WAITS}\n{}\n", way_out("S-2"));
    assert!(dry_run.starts_with(&says), "{dry_run}");
    assert_eq!(queue.show(2)["queued_start"], Value::Null);

    let queued = queue.queue(&[2, 3, 4]);
    for says in [
        format!("S-2: queued to start · {WAITS}\nS-3: queued to start · {WAITS}\n"),
        way_out("KEY"),
    ] {
        assert!(queued.contains(&says), "{queued}");
    }
    assert_eq!(queued.matches("squash").count(), 1, "{queued}");
    assert_eq!(queue.statuses()[1..], ["ready", "ready", "in_progress"]);
    assert_eq!(
        queue.events(2, "start_queued"),
        ["waits until S-1 is merged into main"]
    );

    // There is no room, so that is all they wait for now.
    git(&queue.board.project, &["merge", "--quiet", BRANCH]);
    queue.everybody_syncs();
    assert_eq!(
        queue.show(2)["queued_start"]["waits_for_merge"],
        Value::Null
    );
    assert_eq!(queue.show(3)["queued_start"]["ahead"], 1);
    queue.moved(4, "review");
    assert_eq!(queue.turns(), ["S-2"]);
}

#[test]
fn an_item_starts_as_ever_if_there_is_no_branch_to_wait_for() {
    // Nobody has worked on S-1 in a worktree.
    let queue = Queue::new(2, "");
    queue.depends(2, 1);
    queue.queue(&[2]);
    for status in ["in-progress", "review", "done"] {
        queue.moved(1, status);
    }
    assert_eq!(queue.turns(), ["S-2"]);

    // Somebody has deleted the branch.
    let queue = accepted();
    let (project, checkout) = (&queue.board.project, queue.checkout(1));
    let checkout = checkout.to_str().expect("UTF-8");
    git(project, &["worktree", "remove", "--force", checkout]);
    git(project, &["branch", "--quiet", "-D", BRANCH]);
    queue.everybody_syncs();
    assert_eq!(queue.turns(), ["S-2"]);

    // Items work in the main checkout by now.
    let queue = accepted();
    queue.board.configure("");
    queue.everybody_syncs();
    assert_eq!(queue.turns(), ["S-2"]);

    // It is no Git repository any more.
    let queue = accepted();
    fs::remove_dir_all(queue.board.project.join(".git")).expect("remove");
    queue.everybody_syncs();
    assert_eq!(queue.turns(), ["S-2"]);
}

/// Neither leaves the commits of the branch in `main`.
#[test]
fn after_a_merge_that_git_cannot_see_the_human_starts_the_item() {
    for squash in [true, false] {
        let queue = accepted();
        let project = &queue.board.project;
        fs::write(project.join("newer"), "").expect("write");
        git(project, &["add", "."]);
        git(project, &["commit", "--quiet", "-m", "newer on main"]);
        if squash {
            git(project, &["merge", "--quiet", "--squash", BRANCH]);
            git(project, &["commit", "--quiet", "-m", "S-1, squashed"]);
        } else {
            git(project, &["cherry-pick", BRANCH]);
        }
        queue.everybody_syncs();
        assert_eq!(queue.turns(), Vec::<String>::new());
        let shown = queue.board.ok(&["item", "show", "S-2"]);
        assert!(shown.contains(&way_out("S-2")), "{shown}");

        queue.board.ok(&["item", "start", "S-2"]);
        assert_eq!(queue.statuses(), ["done", "in_progress"]);
        assert!(has_the_work(&queue));
        assert_eq!(
            queue.events(2, "start_unqueued"),
            ["a human started it before its turn"]
        );
    }
}

#[test]
fn a_plain_start_reminds_of_the_merge_once_and_starts() {
    let queue = Queue::new(3, "");
    queue.depends(2, 1);
    queue.depends(3, 1);
    worked_on(&queue);
    // As long as S-1 is not Done, whoever starts S-2 has said that this does not matter.
    let forced = ["item", "start", "S-2", "--force", "--dry-run"];
    let forced = queue.board.ok(&forced);
    assert!(!forced.contains("as far as Git"), "{forced}");
    queue.board.ok(&["item", "move", "S-1", "done"]);

    let dry_run = queue.board.ok(&["item", "start", "S-2", "--dry-run"]);
    assert!(
        dry_run.contains(&format!("warning: {REMINDER}\n")),
        "{dry_run}"
    );
    let output = queue.board.run(&["item", "start", "S-2"]);
    let said = [&output.stdout[..], &output.stderr].concat();
    let said = String::from_utf8(said).expect("UTF-8");
    assert!(output.status.success(), "{said}");
    assert_eq!(said.matches(REMINDER).count(), 1, "{said}");
    assert_eq!(queue.statuses(), ["done", "in_progress", "ready"]);
    assert!(!has_the_work(&queue));

    git(&queue.board.project, &["merge", "--quiet", BRANCH]);
    let started = queue.json(&["item", "start", "S-3", "--json"]);
    assert_eq!(started["warning"], Value::Null);
}

/// The human has moved S-1 past the Finalizer. What that means for S-2 is as it always was.
#[test]
fn nothing_changes_where_a_finalizer_merges() {
    let queue = Queue::new(3, FINALIZE);
    queue.depends(2, 1);
    queue.depends(3, 1);
    queue.queue(&[2]);
    worked_on(&queue);
    queue.moved(1, "done");
    assert_eq!(queue.turns(), ["S-2"]);
    let started = queue.json(&["item", "start", "S-3", "--json"]);
    assert_eq!(started["warning"], Value::Null);
}

/// S-2 is for `mini`, and works on the commits that this computer sends along.
#[test]
fn an_item_for_another_machine_waits_for_the_merge_as_well() {
    let machines = with_limits("");
    let mac = &machines.mac;
    let repo = mac.path("demo");
    machines.tick();
    mac.ok(&["item", "edit", "S-1", "--clear-machine"]);
    for blocked in ["S-2", "S-3"] {
        mac.ok(&["item", "depend", blocked, "--on", "S-1"]);
    }
    git(&repo, &["switch", "--quiet", "-c", BRANCH]);
    fs::write(repo.join("from-s-1"), "").expect("write");
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "--quiet", "-m", "S-1"]);
    git(&repo, &["switch", "--quiet", "main"]);
    mac.ok(&["item", "start", "S-2", "--queue"]);
    for status in ["in-progress", "review", "done"] {
        mac.ok(&["item", "move", "S-1", status, "--force"]);
    }
    machines.tick();
    assert!(machines.starts().is_empty());
    let shown = mac.ok(&["item", "show", "S-2"]);
    let says = format!("queued to start on mini · {WAITS} (claude)\n");
    assert!(shown.contains(&says), "{shown}");
    assert!(shown.contains(&way_out("S-2")), "{shown}");

    // Whoever does not want to wait is reminded.
    let dispatched = machines.start_here(&["item", "start", "S-3"]);
    let reminder = REMINDER.replace("S-2", "S-3");
    assert_eq!(dispatched.matches(&reminder).count(), 1, "{dispatched}");

    git(&repo, &["merge", "--quiet", "--no-ff", "--no-edit", BRANCH]);
    let merged = git(&repo, &["rev-parse", "main"]);
    machines.tick();
    let start = machines.starts().pop().expect("a start");
    assert_eq!(key(&start), "S-2");
    assert_eq!(payload(&start)["base"]["commit"], merged);
}

/// The board does without worktrees. That makes no difference to an item that may go elsewhere.
#[test]
fn the_queue_chooses_no_machine_before_the_merge() {
    let machines = three_machines(3, "[machines.air]\npriority = 1\n");
    let mac = &machines.mac;
    let repo = mac.path("demo");
    mac.ok(&["item", "depend", "S-2", "--on", "S-1"]);
    git(&repo, &["branch", BRANCH]);
    machines.commit("on main");
    git(&repo, &["switch", "--quiet", BRANCH]);
    git(&repo, &["commit", "--quiet", "--allow-empty", "-m", "S-1"]);
    git(&repo, &["switch", "--quiet", "main"]);
    for status in ["in-progress", "review", "done"] {
        mac.ok(&["item", "move", "S-1", status, "--force"]);
    }
    let said = machines.queue(&["S-2", "S-3"], &[]);
    assert_eq!(said[0]["queued_start"]["waits_for_merge"][0]["item"], "S-1");
    assert_eq!(outcomes(&said)[1], "air");
    assert_eq!(machines.given_away(), ["S-3 air"]);

    git(&repo, &["merge", "--quiet", "--no-edit", BRANCH]);
    machines.tick();
    assert_eq!(machines.given_away(), ["S-3 air", "S-2 air"]);
}
