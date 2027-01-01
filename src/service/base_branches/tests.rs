//! Computers with a clone each of the same repository, and a stand-in for the Hub between
//! them. `follow` is called where a process of its own does that otherwise.

use super::*;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use rusqlite::Connection;
use serde_json::Value;

use super::super::follow::Reason;
use super::super::hub::tests::Computer;
use super::super::hub::{self, connect, invite};
use super::super::joined_boards::join;
use super::super::messages::commits::tell;
use super::super::shared_boards::tests::{git, main_machine};
use crate::domain::Board;
use crate::service::bundle::tests::shell;
use crate::test_hub::{Message, TestHub};

/// A computer that has joined the board `demo`.
struct Other {
    computer: Computer,
    name: &'static str,
    clone: PathBuf,
}

impl Other {
    fn new(mac: &mut Computer, demo: &Board, name: &'static str) -> Self {
        let mut computer = Computer::new();
        let code = invite(&mut mac.store, name).expect("invite").code;
        connect(&mut computer.store, &code).expect("connect");
        let clone = computer.dir.path().join("clone");
        let mut other = Self {
            computer,
            name,
            clone,
        };
        other.clone_again(demo);
        other.join();
        other
    }

    fn clone_again(&self, demo: &Board) {
        let from = demo.repo_root.as_deref().expect("a repository");
        let to = self.clone.display().to_string();
        git(self.computer.dir.path(), &["clone", "-q", from, &to]);
    }

    fn join(&mut self) {
        let store = &mut self.computer.store;
        join(store, &self.clone, None, &Config::default()).expect("join");
    }

    fn step(&mut self) {
        self.computer.check_in().expect("a step");
    }

    fn follow(&mut self) -> FastForward {
        let mut followed = follow(&mut self.computer.store, None).expect("follow");
        let (_, result) = followed.remove(0).result.expect("something has arrived");
        result.expect("no problem")
    }

    /// What this computer does within seconds after there is a message for it.
    fn get(&mut self) -> FastForward {
        self.step();
        let outcome = self.follow();
        self.step();
        outcome
    }

    fn at(&self, reference: &str) -> String {
        git(&self.clone, &["rev-parse", reference])
    }

    fn here(&self) -> BaseHere {
        let joined = self.computer.store.joined_boards().expect("list");
        let base = base_here(&self.computer.store, &joined[0]);
        base.expect("read").expect("something has arrived")
    }

    /// Whether the next step would have the branch follow, that long from now.
    fn is_due(&mut self, seconds: i64) -> bool {
        let now = Timestamp::now() + SignedDuration::from_secs(seconds);
        let store = &mut self.computer.store;
        let claimed = store.claim_bases_to_follow(now, SignedDuration::ZERO);
        claimed.expect("read") == ["demo"]
    }
}

/// `mac` shares the board `demo`, and the others have joined it.
struct Machines {
    hub: TestHub,
    mac: Computer,
    repo: PathBuf,
    demo: Board,
}

impl Machines {
    fn new() -> Self {
        let hub = TestHub::start();
        let (mac, demo) = main_machine(&hub);
        let repo = PathBuf::from(demo.repo_root.as_deref().expect("a repository"));
        Self {
            hub,
            mac,
            repo,
            demo,
        }
    }

    /// The others have what is on `mac`.
    fn with<const N: usize>(names: [&'static str; N]) -> (Self, [Other; N]) {
        let mut machines = Self::new();
        let mut others = names.map(|name| Other::new(&mut machines.mac, &machines.demo, name));
        for other in &mut others {
            other.step();
        }
        machines.step();
        for other in &mut others {
            assert_eq!(other.get(), FastForward::Unchanged);
        }
        machines.step();
        (machines, others)
    }

    fn step(&mut self) {
        self.mac.check_in().expect("a step");
    }

    /// Commit a file on `mac`, as the human or a Finalizer does. Returns the commit.
    fn commit(&self, name: &str) -> String {
        std::fs::write(self.repo.join(name), name).expect("write");
        git(&self.repo, &["add", name]);
        git(&self.repo, &["commit", "-q", "-m", name]);
        self.head()
    }

    fn head(&self) -> String {
        git(&self.repo, &["rev-parse", "main"])
    }

    /// The messages about the Base Branch for a Machine.
    fn sent_to(&self, name: &str) -> Vec<Message> {
        let to = self.hub.machine_id(name);
        let mut messages = self.hub.messages();
        messages.retain(|message| message.kind == "base" && message.to == to);
        messages
    }

    /// Those of them that it has not got yet.
    fn waiting_for(&self, name: &str) -> Vec<Message> {
        let mut messages = self.sent_to(name);
        messages.retain(|message| !message.is_taken && !message.is_withdrawn);
        messages
    }

    fn places(&self) -> Vec<(String, Place)> {
        let board = &self.mac.store.shared_boards().expect("list")[0];
        let base = base_elsewhere(&self.mac.store, board, &Config::default());
        let base = base.expect("read").expect("somebody has joined");
        assert_eq!((&*base.branch, base.commit), ("main", self.head()));
        base.machines
    }

    fn place_of(&self, name: &str) -> (PlaceState, bool) {
        let mut places = self.places().into_iter();
        let (_, place) = places.find(|(machine, _)| machine == name).expect("listed");
        (place.state, place.has_arrived)
    }

    fn place(&self, name: &str) -> Place {
        let mut places = self.places().into_iter();
        let (_, place) = places.find(|(machine, _)| machine == name).expect("listed");
        place
    }

    /// What `name` last told the Main Machine in a `has`, newest last.
    fn has_messages(&self, name: &str) -> Vec<Value> {
        let from = self.hub.machine_id(name);
        let messages = self.hub.messages();
        let messages = messages.into_iter().filter(|message| {
            message.kind == "has" && message.from == from && !message.is_withdrawn
        });
        let payloads = messages.map(|message| serde_json::from_str(&message.payload));
        payloads.map(|it| it.expect("json")).collect()
    }
}

fn commit_in(message: &Message) -> String {
    let payload: Value = serde_json::from_str(&message.payload).expect("json");
    assert_eq!(
        (&payload["format"], &payload["branch"]),
        (&1.into(), &"main".into())
    );
    payload["commit"].as_str().expect("a commit").to_string()
}

#[test]
fn what_is_new_on_the_main_machine_gets_to_all_others() {
    let (mut machines, [mut mini, mut air]) = Machines::with(["mini", "air"]);
    let up_to_date = (PlaceState::UpToDate, true);
    assert_eq!(machines.place_of("mini"), up_to_date);

    for round in ["one", "two"] {
        let before = machines.head();
        machines.commit(round);
        let new = machines.commit(&format!("{round}, second"));
        assert_eq!(machines.place_of("mini"), (PlaceState::Behind(2), false));
        machines.step();
        for other in [&mut mini, &mut air] {
            // Only what it lacks.
            let sent = machines.sent_to(other.name).pop().expect("sent");
            assert_eq!(commit_in(&sent), new);
            let bundle = machines
                .hub
                .file("demo", sent.file.as_deref().expect("a file"));
            let bundle = String::from_utf8_lossy(&bundle);
            assert!(bundle.contains(&format!("\n-{before} ")), "{bundle}");

            assert_eq!(other.get(), FastForward::Advanced(2));
            assert_eq!([other.at("main"), other.at("hub/main")], [&*new; 2]);
            assert_eq!(git(&other.clone, &["status", "--porcelain"]), "");
            assert_eq!(other.here().outcome, Some(FastForward::Unchanged));
        }
        machines.step();
        let names: Vec<String> = machines
            .places()
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        assert_eq!(names, ["air", "mini"]);
        assert_eq!(
            [machines.place_of("mini"), machines.place_of("air")],
            [up_to_date; 2]
        );
    }

    // It looks again a minute later, and says nothing when nothing has changed.
    let messages = machines.hub.messages().len();
    machines.step();
    for other in [&mut mini, &mut air] {
        assert!(!other.is_due(0) && other.is_due(60));
        other.follow();
        other.step();
    }
    assert_eq!(machines.hub.messages().len(), messages);
}

/// While `config.toml` cannot be read, the Main Machine reports no Base Branch, but it stays
/// online. Once the file is readable again, the next `has` and step bring the new commit.
#[test]
fn without_readable_settings_the_base_branch_is_not_reported() {
    let (mut machines, [mut mini]) = Machines::with(["mini"]);
    let before = machines.sent_to("mini").len();
    let waiting = machines.waiting_for("mini").len();
    let new = machines.commit("new");
    assert_eq!(machines.place_of("mini"), (PlaceState::Behind(1), false));

    let checks = machines.hub.times("machines.checkIn").len();
    hub::check_in_without_settings(&mut machines.mac.store).expect("a step");
    assert!(
        machines.hub.times("machines.checkIn").len() > checks,
        "this computer stays online"
    );
    assert_eq!(
        machines.sent_to("mini").len(),
        before,
        "it reports no Base Branch without its settings"
    );
    assert_eq!(machines.waiting_for("mini").len(), waiting);

    // A command that fell back to the built-in defaults does not report it either.
    let fallback = Config {
        settings_unreadable: true,
        ..Config::default()
    };
    hub::check_in(&mut machines.mac.store, &fallback).expect("a step");
    assert_eq!(machines.sent_to("mini").len(), before);

    // Fixed, the next step sends what is new.
    machines.step();
    let sent = machines.sent_to("mini").pop().expect("sent");
    assert_eq!(commit_in(&sent), new);
    assert_eq!(mini.get(), FastForward::Advanced(1));
}

/// An item that was dispatched together with them needs the same ones.
#[test]
fn it_waits_for_a_process_that_takes_in_the_same_commits() {
    let (mut machines, [mut mini]) = Machines::with(["mini"]);
    let new = machines.commit("new");
    machines.step();
    mini.step();
    // The other process is in the middle of it.
    let alone = hold_worktrees(&mini.clone, Duration::ZERO).expect("nobody else has it");
    let lock = mini.clone.join(".git/refs/remotes/hub/main.lock");
    std::fs::write(&lock, "").expect("lock");
    let outcome = thread::scope(|scope| {
        let following = scope.spawn(|| mini.follow());
        // Git would have given up by now.
        thread::sleep(Duration::from_millis(500));
        std::fs::remove_file(&lock).expect("unlock");
        drop(alone);
        following.join().expect("no problem")
    });
    assert_eq!(outcome, FastForward::Advanced(1));
    assert_eq!(mini.at("refs/remotes/hub/main"), new);
}

#[test]
fn a_machine_that_was_off_gets_only_the_last_state() {
    let (mut machines, [mut mini, mut air]) = Machines::with(["mini", "air"]);
    let before = machines.sent_to("air").len();
    for name in ["one", "two", "three"] {
        let new = machines.commit(name);
        machines.step();
        assert_eq!(mini.get(), FastForward::Advanced(1));
        machines.step();
        let waiting = machines.waiting_for("air");
        assert_eq!(waiting.iter().map(commit_in).collect::<Vec<_>>(), [new]);
    }
    assert_eq!(machines.sent_to("air").len(), before + 3);
    assert_eq!(machines.place_of("air"), (PlaceState::Behind(3), false));

    assert_eq!(air.get(), FastForward::Advanced(3));
    assert_eq!(air.at("main"), machines.head());
    machines.step();
    assert_eq!(machines.place_of("air"), (PlaceState::UpToDate, true));
}

/// Whatever is in the way, the commits are there, and nothing else has changed.
#[test]
fn the_work_of_the_human_stays_as_it_is_until_they_are_done_with_it() {
    let (mut machines, [mut mini, mut air]) = Machines::with(["mini", "air"]);
    machines.commit("shared");
    machines.step();
    for other in [&mut mini, &mut air] {
        other.get();
    }
    std::fs::write(mini.clone.join("shared"), "not committed").expect("write");
    std::fs::write(air.clone.join("own"), "own").expect("write");
    git(&air.clone, &["add", "own"]);
    git(&air.clone, &["commit", "-q", "-m", "own"]);
    let before = [mini.at("main"), air.at("main")];

    let new = machines.commit("new");
    machines.step();
    let stayed = [mini.get(), air.get()];
    machines.step();

    assert_eq!([mini.at("hub/main"), air.at("hub/main")], [&*new; 2]);
    assert_eq!([mini.at("main"), air.at("main")], before);
    let changed = std::fs::read_to_string(mini.clone.join("shared")).expect("read");
    assert_eq!(changed, "not committed");
    let checkout = mini.clone.canonicalize().expect("the clone");
    let reasons = [
        Reason::UncommittedChanges {
            checkout,
            hidden: Vec::new(),
        },
        Reason::OwnCommits(1),
    ];
    for ((outcome, reason), other) in stayed.into_iter().zip(reasons).zip([&mini, &air]) {
        let expected = FastForward::Stayed { reason, behind: 1 };
        assert_eq!(outcome, expected);
        assert_eq!(other.here().outcome, Some(expected));
    }
    assert_eq!(machines.place_of("mini"), (PlaceState::Behind(1), true));
    assert_eq!(machines.place_of("air"), (PlaceState::OwnCommits, true));

    // It tries again by itself, and only says something if that has changed anything.
    let messages = machines.hub.messages().len();
    assert!(!mini.is_due(0) && mini.is_due(60));
    assert!(matches!(mini.get(), FastForward::Stayed { .. }));
    assert_eq!(machines.hub.messages().len(), messages);
    git(&mini.clone, &["checkout", "-q", "shared"]);
    assert_eq!(mini.here().outcome, Some(FastForward::Advanced(1)));
    assert_eq!(mini.get(), FastForward::Advanced(1));
    assert_eq!(mini.at("main"), new);
    assert!(mini.is_due(60) && !mini.is_due(0));
    machines.step();
    assert_eq!(machines.place_of("mini"), (PlaceState::UpToDate, true));
}

#[test]
fn a_reason_appears_changes_and_goes_away_and_is_said_once() {
    let (mut machines, [mut mini]) = Machines::with(["mini"]);
    machines.commit("one");
    machines.step();
    assert_eq!(mini.get(), FastForward::Advanced(1));
    machines.step();
    assert_eq!(machines.place_of("mini"), (PlaceState::UpToDate, true));
    let has_count = |machines: &Machines| machines.has_messages("mini").len();
    let last = |machines: &Machines| machines.has_messages("mini").pop().expect("a has");

    // It looks again, but says nothing when nothing changed.
    let before = has_count(&machines);
    assert_eq!(mini.follow(), FastForward::Unchanged);
    mini.step();
    machines.step();
    assert_eq!(has_count(&machines), before);

    // The human has an uncommitted change there, and a new commit arrives.
    std::fs::write(mini.clone.join("one"), "not committed").expect("write");
    machines.commit("two");
    machines.step();
    assert!(matches!(
        mini.get(),
        FastForward::Stayed {
            reason: Reason::UncommittedChanges { .. },
            behind: 1
        }
    ));
    machines.step();
    assert_eq!(has_count(&machines), before + 1);
    let has = last(&machines);
    let not_followed = &has["not_followed"];
    assert_eq!(not_followed["branch"], "main");
    assert_eq!(not_followed["code"], "uncommitted_changes");
    let reason = not_followed["reason"].as_str().expect("a reason");
    assert!(reason.contains("uncommitted changes"), "{reason}");
    let place = machines.place("mini");
    assert_eq!(
        place.not_followed.as_ref().expect("a reason").code,
        "uncommitted_changes"
    );
    assert_eq!(place.behind, Some(1));

    // The same once more: nothing is sent.
    let count = has_count(&machines);
    assert!(matches!(mini.follow(), FastForward::Stayed { .. }));
    mini.step();
    machines.step();
    assert_eq!(has_count(&machines), count);

    // The change is committed there, so the reason changes.
    git(&mini.clone, &["add", "one"]);
    git(&mini.clone, &["commit", "-q", "-m", "own"]);
    assert!(matches!(
        mini.follow(),
        FastForward::Stayed {
            reason: Reason::OwnCommits(1),
            ..
        }
    ));
    mini.step();
    machines.step();
    assert_eq!(has_count(&machines), count + 1);
    assert_eq!(last(&machines)["not_followed"]["code"], "own_commits");

    // The human goes along with the Base Branch, and the reason goes away.
    git(&mini.clone, &["reset", "-q", "--hard", "hub/main"]);
    assert_eq!(mini.follow(), FastForward::Unchanged);
    mini.step();
    machines.step();
    assert_eq!(has_count(&machines), count + 2);
    assert!(last(&machines).get("not_followed").is_none());
    assert_eq!(machines.place_of("mini"), (PlaceState::UpToDate, true));
    assert_eq!(machines.place("mini").not_followed, None);

    // And it is not said again.
    assert_eq!(mini.follow(), FastForward::Unchanged);
    mini.step();
    machines.step();
    assert_eq!(has_count(&machines), count + 2);
}

#[test]
fn a_process_that_is_stuck_reports_that_the_update_makes_no_progress() {
    let (mut machines, [mut mini]) = Machines::with(["mini"]);
    machines.commit("one");
    machines.step();
    assert_eq!(mini.get(), FastForward::Advanced(1));
    machines.step();
    machines.commit("two");
    machines.step();
    mini.step();
    let board_id = mini.computer.store.joined_boards().expect("list")[0].board_id;
    let store_path = mini.computer.store.path().expect("a file");
    let lock = store_path.with_extension(format!("hub-follow-{board_id}.lock"));
    let held = File::create(&lock).expect("lock file");
    held.lock().expect("lock");
    let since = Timestamp::now() - SignedDuration::from_mins(5);
    std::fs::write(&lock, format!("4711 {since}\n")).expect("write");

    let followed = follow(&mut mini.computer.store, None).expect("follow");
    assert!(followed[0].result.is_none());
    assert!(followed[0].busy.as_ref().is_some_and(Busy::is_stuck));
    mini.step();
    machines.step();
    let last = machines.has_messages("mini").pop().expect("a has");
    assert_eq!(last["not_followed"]["code"], "busy");
    let place = machines.place("mini");
    assert_eq!(place.not_followed.as_ref().expect("a reason").code, "busy");
    let count = machines.has_messages("mini").len();

    // A little later the same is not said again.
    assert!(
        follow(&mut mini.computer.store, None).expect("follow")[0]
            .busy
            .as_ref()
            .is_some_and(Busy::is_stuck)
    );
    mini.step();
    machines.step();
    assert_eq!(machines.has_messages("mini").len(), count);

    drop(held);
    std::fs::remove_file(&lock).expect("remove");
    assert_eq!(mini.follow(), FastForward::Advanced(1));
    mini.step();
    machines.step();
    assert!(
        machines
            .has_messages("mini")
            .pop()
            .expect("a has")
            .get("not_followed")
            .is_none()
    );
    assert_eq!(machines.place_of("mini"), (PlaceState::UpToDate, true));
}

#[test]
fn reasons_and_errors_become_the_codes_of_the_protocol() {
    for (reason, code) in [
        (Reason::NoBranch, "no_branch"),
        (
            Reason::Unfinished {
                checkout: PathBuf::from("/code/shop"),
            },
            "unfinished",
        ),
        (Reason::OwnCommits(2), "own_commits"),
        (Reason::Rewritten { own: 1 }, "rewritten"),
        (
            Reason::UncommittedChanges {
                checkout: PathBuf::from("/code/shop"),
                hidden: Vec::new(),
            },
            "uncommitted_changes",
        ),
        (
            Reason::UntrackedFiles {
                checkout: PathBuf::from("/code/shop"),
                files: vec!["new".into()],
            },
            "untracked_files",
        ),
        (
            Reason::HalfWritten {
                checkout: PathBuf::from("/code/shop"),
                files: vec!["new".into()],
                note: PathBuf::from("/code/shop/.git/note"),
            },
            "half_written",
        ),
        (
            Reason::Interrupted {
                checkout: PathBuf::from("/code/shop"),
                files: vec!["new".into()],
                note: PathBuf::from("/code/shop/.git/note"),
            },
            "half_written",
        ),
        (
            Reason::LostRecord {
                checkout: PathBuf::from("/code/shop"),
                files: vec!["new".into()],
                record: PathBuf::from("/code/shop/.git/record"),
            },
            "half_written",
        ),
    ] {
        let not_followed = not_followed_of("main", reason.code(), reason.to_string());
        assert_eq!(not_followed.code, code);
        assert_eq!(not_followed.reason, reason.to_string());
    }
    let error = |error: anyhow::Error| not_followed_of_error("main", &error).code;
    let missing: anyhow::Error = BundleError::MissingCommits(vec!["c1".to_string()]).into();
    assert_eq!(error(missing), "not_arrived");
    let old: anyhow::Error = GitTooOld {
        found: "2.29.9".to_string(),
    }
    .into();
    assert_eq!(error(old), "git_too_old");
    let write: anyhow::Error = WriteFailed("disk full".to_string()).into();
    assert_eq!(error(write), "write_failed");
    let left = anyhow::anyhow!("failed").context(FilesLeft("could not put back".to_string()));
    assert_eq!(error(left), "half_written");
    assert_eq!(error(anyhow::anyhow!("something else")), "failed");
}

#[test]
fn a_code_that_is_not_known_is_shown_as_its_reason() {
    let unknown = NotFollowed {
        branch: "main".to_string(),
        code: "from_the_future".to_string(),
        reason: "a newer machine says this".to_string(),
    };
    let text = not_followed_text(&unknown, "mini");
    assert_eq!(text.what.to_string(), "a newer machine says this");
    assert_eq!(
        text.advice.to_string(),
        "run `herdr-scrum hub status` on mini"
    );
    let known = NotFollowed {
        branch: "main".to_string(),
        code: "uncommitted_changes".to_string(),
        reason: "/code/shop has uncommitted changes".to_string(),
    };
    let text = not_followed_text(&known, "mini");
    assert_eq!(
        text.what.to_string(),
        "the checkout has uncommitted changes: /code/shop has uncommitted changes"
    );
    assert_eq!(
        text.advice.to_string(),
        "commit, stash or undo them on mini"
    );
}

#[test]
fn a_reason_of_more_than_one_line_is_shown_on_one_line() {
    let known = NotFollowed {
        branch: "main".to_string(),
        code: not_followed::WRITE_FAILED.to_string(),
        reason: "error: external filter failed\n\
                 fatal: /code/demo/.git/objects/tmp_objdir-scrum-Ab12Cd/files/third: smudge \
                 filter failed\n"
            .to_string(),
    };
    let text = not_followed_text(&known, "mini");
    assert_eq!(
        text.what.to_string(),
        "writing files failed: error: external filter failed fatal: \
         /code/demo/.git/objects/tmp_objdir-scrum-*/files/third: smudge filter failed"
    );
    assert!(!text.what.to_string().contains('\n'));

    let unknown = NotFollowed {
        branch: "main".to_string(),
        code: "from_the_future".to_string(),
        reason: "first line\nsecond line\r\nthird line".to_string(),
    };
    assert_eq!(
        not_followed_text(&unknown, "mini").what.to_string(),
        "first line second line third line"
    );

    let place = Place {
        state: PlaceState::Behind(1),
        has_arrived: true,
        behind: Some(1),
        not_followed: Some(known),
        problem: None,
    };
    let report = not_followed_report(&place, "mini", "main").expect("a report");
    let report = report.to_string();
    assert!(!report.contains('\n'), "{report}");
    assert!(
        report.contains("tmp_objdir-scrum-*/files/third"),
        "{report}"
    );
}

#[test]
fn a_reason_keeps_the_whitespace_within_a_line() {
    let command = "git -C '/code/shop  two' reset -q --pathspec-from-file=/tmp/note";
    let known = NotFollowed {
        branch: "main".to_string(),
        code: not_followed::HALF_WRITTEN.to_string(),
        reason: format!("an attempt to follow failed\n{command}\n\terror: last line"),
    };
    let text = not_followed_text(&known, "mini");
    assert_eq!(
        text.what.to_string(),
        format!(
            "some files could not be put back after a failed update: an attempt to follow \
             failed {command} error: last line"
        )
    );
    assert_eq!(one_line_reason("a\t  b  c"), "a\t  b  c");

    let reason = Reason::HalfWritten {
        checkout: PathBuf::from("/code/shop  two"),
        files: vec!["third".into()],
        note: PathBuf::from("/code/shop/.git/note"),
    };
    let not_followed = not_followed_of("main", reason.code(), reason.to_string());
    let command = "git -C '/code/shop  two' reset -q --pathspec-from-file='/code/shop/.git/note'";
    assert!(
        not_followed.reason.contains(command),
        "{}",
        not_followed.reason
    );
    let shown = not_followed_text(&not_followed, "mini");
    assert!(shown.what.to_string().contains(command), "{}", shown.what);
}

#[test]
fn a_reason_put_on_one_line_twice_stays_as_it_is() {
    let reason = "error: external filter failed\n\
                  fatal: /code/demo/.git/objects/tmp_objdir-scrum-Ab12Cd/files/third: smudge \
                  filter failed";
    let once = one_line_reason(reason);
    assert_eq!(
        once,
        "error: external filter failed fatal: \
         /code/demo/.git/objects/tmp_objdir-scrum-*/files/third: smudge filter failed"
    );
    assert_eq!(one_line_reason(&once), once);
}

#[test]
fn a_reason_that_differs_only_in_a_temporary_directory_is_said_once() {
    let (mut machines, [mut mini]) = Machines::with(["mini"]);
    let failure = |temporary: &str| {
        let reason = format!(
            "git read-tree -m -u failed: error: external filter failed\n\
             fatal: {temporary}/files/third: smudge filter failed"
        );
        let error = anyhow::Error::new(WriteFailed(reason));
        not_followed_of_error("main", &error)
    };
    let first = failure("/code/demo/.git/objects/tmp_objdir-scrum-Ab12Cd");
    let second = failure("/code/demo/.git/objects/tmp_objdir-scrum-Zy98Xw");
    assert_eq!(first.code, not_followed::WRITE_FAILED);
    assert_eq!(first, second);
    assert_eq!(
        first.reason,
        "git read-tree -m -u failed: error: external filter failed fatal: \
         /code/demo/.git/objects/tmp_objdir-scrum-*/files/third: smudge filter failed"
    );

    let board = mini
        .computer
        .store
        .joined_boards()
        .expect("joined")
        .remove(0);
    let mut base = mini
        .computer
        .store
        .received_base(&board.hub_id)
        .expect("read")
        .expect("a base");
    let before = machines.has_messages("mini").len();
    {
        let store = &mut mini.computer.store;
        tell_what_is_here(store, &board, &mut base, Some(&first)).expect("tell");
    }
    mini.step();
    machines.step();
    let after_first = machines.has_messages("mini").len();
    assert_eq!(after_first, before + 1);

    // Only the temporary directory is another one: nothing is sent again.
    {
        let store = &mut mini.computer.store;
        tell_what_is_here(store, &board, &mut base, Some(&second)).expect("tell");
    }
    mini.step();
    machines.step();
    assert_eq!(machines.has_messages("mini").len(), after_first);
}

#[test]
fn a_rewritten_history_moves_no_branch_of_another_machine() {
    let (mut machines, [mut mini]) = Machines::with(["mini"]);
    let kept = machines.head();
    let old = machines.commit("one");
    machines.step();
    mini.get();
    git(&machines.repo, &["reset", "-q", "--hard", &kept]);
    let new = machines.commit("other");
    machines.step();
    let expected = FastForward::Stayed {
        reason: Reason::Rewritten { own: 0 },
        behind: 1,
    };
    assert_eq!(mini.get(), expected);
    machines.step();
    assert_eq!(
        [mini.at("main"), mini.at("hub/main")],
        [old.clone(), new.clone()]
    );
    assert_eq!(machines.place_of("mini"), (PlaceState::Rewritten(1), true));

    // Also back to what is a part of the history there.
    git(&machines.repo, &["reset", "-q", "--hard", &kept]);
    machines.step();
    mini.get();
    machines.step();
    assert_eq!([mini.at("main"), mini.at("hub/main")], [old, kept]);
    assert_eq!(machines.place_of("mini"), (PlaceState::Rewritten(0), true));

    // The human there goes along.
    git(&mini.clone, &["reset", "-q", "--hard", "hub/main"]);
    assert_eq!(mini.get(), FastForward::Unchanged);
    machines.step();
    assert_eq!(machines.place_of("mini"), (PlaceState::UpToDate, true));
}

/// What a Machine has said may not be true any more, for example after a new clone.
#[test]
fn what_builds_on_commits_that_are_not_there_is_sent_again() {
    let (mut machines, [mut mini]) = Machines::with(["mini"]);
    let kept = machines.commit("one");
    machines.step();
    mini.get();
    machines.step();
    git(&mini.clone, &["checkout", "-q", "-B", "main", "main~1"]);
    git(&mini.clone, &["update-ref", "-d", "refs/remotes/hub/main"]);
    git(&mini.clone, &["reflog", "expire", "--expire=now", "--all"]);
    git(&mini.clone, &["gc", "-q", "--prune=now"]);
    let is_there = |commit: &str| rev_parse(&mini.clone, commit).is_some();
    assert!(!is_there(&kept));

    let new = machines.commit("two");
    machines.step();
    mini.step();
    let mut followed = follow(&mut mini.computer.store, Some("demo")).expect("follow");
    let (_, result) = followed.remove(0).result.expect("something has arrived");
    let error = result.expect_err("it lacks a commit").to_string();
    assert!(error.contains(&kept), "{error}");
    let here = mini.here();
    assert_eq!(here.outcome, None);
    assert!(here.problem.expect("a problem").contains(&kept));

    mini.step();
    machines.step();
    assert_eq!(mini.get(), FastForward::Advanced(2));
    assert_eq!(mini.at("main"), new);
    assert_eq!(mini.here().problem, None);
    machines.step();
    assert_eq!(machines.place_of("mini"), (PlaceState::UpToDate, true));

    // If it lacks them again it gets them again, but not if that has not helped.
    let joined = mini.computer.store.joined_boards().expect("list").remove(0);
    let mut say_what_is_there = |commits: &[String]| {
        let before = machines.sent_to("mini").len();
        let store = &mut mini.computer.store;
        tell(store, &joined.hub_id, &joined.main_machine_id, commits).expect("write");
        mini.step();
        machines.step();
        mini.step();
        machines.sent_to("mini").len() - before
    };
    assert_eq!(say_what_is_there(std::slice::from_ref(&kept)), 1);
    assert_eq!(say_what_is_there(&[kept]), 0);
    assert_eq!(say_what_is_there(&[new]), 0, "it has all");
}

/// The Hub drops all messages for a Machine that leaves a board, also those on their way.
#[test]
fn a_machine_that_comes_back_gets_what_was_lost_when_it_left() {
    let (mut machines, [mut mini, _air]) = Machines::with(["mini", "air"]);
    let new = machines.commit("one");
    machines.step();
    machines.hub.leave("demo", "mini");
    mini.join();
    mini.step();
    machines.step();
    assert_eq!(mini.get(), FastForward::Advanced(1));
    assert_eq!(mini.at("main"), new);

    // Nobody sends anything to one that has left for good.
    machines.hub.leave("demo", "mini");
    let sent = machines.hub.messages().len();
    machines.commit("two");
    machines.step();
    assert_eq!(machines.hub.messages().len(), sent + 1, "for `air`");
    assert_eq!(
        machines
            .mac
            .store
            .message_status()
            .expect("status")
            .last_problem,
        None
    );
    let places = machines.places();
    assert_eq!(places.len(), 1, "{places:?}");
}

#[test]
fn the_hub_does_not_forget_what_waits_for_a_machine_that_is_off_for_long() {
    let (mut machines, [mut mini]) = Machines::with(["mini"]);
    machines.commit("one");
    machines.step();
    let first = machines.waiting_for("mini");
    machines.step();
    assert_eq!(machines.waiting_for("mini"), first);
    let database = machines.mac.dir.path().join("scrum.db");
    let database = Connection::open(database).expect("open");
    let age = |days: i64| {
        let at = Timestamp::now() - SignedDuration::from_hours(days * 24);
        let changed = database.execute("UPDATE sent_base SET sent_at = ?1", [at.to_string()]);
        assert_eq!(changed.expect("write"), 1);
    };
    age(19);
    machines.step();
    assert_eq!(machines.waiting_for("mini"), first);
    age(21);
    machines.step();
    let second = machines.waiting_for("mini");
    assert_eq!(second.len(), 1);
    assert_ne!(second[0].id, first[0].id);

    // One that is up to date needs none, however long ago that was.
    mini.get();
    machines.step();
    age(21);
    let sent = machines.sent_to("mini").len();
    machines.step();
    assert_eq!(machines.sent_to("mini").len(), sent);
}

/// The process can end at any request, before the Hub has done what it asks for or after that.
/// Getting the computers ready takes longer than one case, so several use the same ones.
#[test]
fn it_arrives_wherever_the_process_of_the_main_machine_stops() {
    let try_it = |machines: &mut Machines, mini: &mut Other, count: usize, is_done: bool| {
        let case = format!("after {count}, {is_done}");
        // Nothing is left of the case before.
        assert_eq!(machines.waiting_for("mini").len(), 0, "{case}");
        let place = machines.place_of("mini");
        assert_eq!(place, (PlaceState::UpToDate, true), "{case}");

        let first = machines.commit(&case);
        machines.step();
        machines.commit("two");
        machines.hub.cut_off(Some((count, is_done)));
        let _ = machines.mac.check_in();
        let was_cut = machines.hub.is_cut_off();
        machines.hub.cut_off(None);

        // What the first message says is right again now.
        git(&machines.repo, &["reset", "-q", "--hard", &first]);
        let_a_minute_pass(machines);
        machines.step();
        assert_eq!(machines.waiting_for("mini").len(), 1, "{case}");
        assert_eq!(mini.get(), FastForward::Advanced(1), "{case}");
        let there = [mini.at("main"), mini.at("hub/main")];
        assert_eq!(there, [&*first; 2], "{case}");
        machines.step();
        was_cut
    };
    let next = AtomicUsize::new(0);
    let most = AtomicUsize::new(0);
    thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                let (mut machines, [mut mini]) = Machines::with(["mini"]);
                loop {
                    let count = next.fetch_add(1, Ordering::Relaxed);
                    let was_cut = [false, true]
                        .map(|is_done| try_it(&mut machines, &mut mini, count, is_done));
                    if was_cut == [false; 2] {
                        break;
                    }
                    most.fetch_max(count, Ordering::Relaxed);
                }
            });
        }
    });
    // Among them are taking back the first message, and uploading and sending the second.
    let most = most.into_inner();
    assert!(most > 7, "{most}");
}

/// Whatever has failed can be tried again now.
fn let_a_minute_pass(machines: &Machines) {
    let database = Connection::open(machines.mac.dir.path().join("scrum.db")).expect("open");
    let earlier = "2020-01-01T00:00:00Z";
    let update = "UPDATE outgoing_message SET retry_at = ?1 WHERE retry_at IS NOT NULL";
    database.execute(update, [earlier]).expect("write");
}

#[test]
fn a_board_that_nobody_has_joined_costs_nothing() {
    let mut machines = Machines::new();
    let requests = |machines: &mut Machines| {
        let before = machines.hub.requests().len();
        machines.step();
        machines.hub.requests().split_off(before)
    };
    let usual = requests(&mut machines);
    machines.commit("one");
    assert_eq!(requests(&mut machines), usual);
    let mut watch = BaseWatch::default();
    let no_config = || -> Config { panic!("nothing is read") };
    assert!(!watch.has_news(&machines.mac.store, &no_config));
    let board = &machines.mac.store.shared_boards().expect("list")[0];
    let base = base_elsewhere(&machines.mac.store, board, &Config::default());
    assert_eq!(base.expect("read"), None);

    // One that everybody has costs no request either.
    let (mut machines, _others) = Machines::with(["mini"]);
    assert_eq!(requests(&mut machines), usual);
}

#[test]
fn a_look_finds_out_that_the_branch_has_moved() {
    let (machines, _others) = Machines::with(["mini"]);
    let mut watch = BaseWatch::default();
    let store = &machines.mac.store;
    let run = |args: &[&str]| git(&machines.repo, args);
    let main = "[worktree]\nbase_branch = \"main\"";
    for settings in ["", main] {
        let config = || toml::from_str::<Config>(settings).expect("a config");
        let mut has_news = || watch.has_news(store, &config);
        has_news();
        assert!(!has_news(), "{settings}");
        machines.commit(&format!("one {}", settings.len()));
        assert!(has_news(), "{settings}");
        assert!(!has_news(), "{settings}");
        run(&["commit", "-q", "--allow-empty", "--amend", "-m", "other"]);
        assert!(has_news(), "{settings}");
        // Git moves all branches to one file, and later on back again.
        run(&["pack-refs", "--all"]);
        has_news();
        run(&["update-ref", "refs/heads/main", "main~1"]);
        assert!(has_news(), "{settings}");
        run(&["branch", "-f", "another"]);
        assert!(!has_news(), "{settings}: that is not the base branch");
    }
    // Without a setting, it is whatever the main checkout is on.
    let config = Config::default;
    watch.has_news(store, &config);
    run(&["switch", "-q", "another"]);
    assert!(watch.has_news(store, &config));
}

#[test]
fn a_message_from_a_board_that_was_not_joined_has_no_effect() {
    let (mut machines, [mut mini]) = Machines::with(["mini"]);
    let joined = mini.computer.store.joined_boards().expect("list").remove(0);
    mini.computer
        .store
        .leave_board(joined.board_id)
        .expect("leave");
    machines.commit("one");
    machines.step();
    mini.step();
    let states = mini.computer.store.message_states();
    let (_, state, why) = states.last().expect("a message");
    assert_eq!(state, "ignored", "{why:?}");
    assert!(
        follow(&mut mini.computer.store, None)
            .expect("follow")
            .is_empty()
    );
    let error = follow(&mut mini.computer.store, Some("demo")).expect_err("not joined");
    assert!(
        error.to_string().contains("has not joined a board demo"),
        "{error}"
    );
}

#[test]
fn a_clone_without_the_branch_only_gets_the_commits() {
    let (mut machines, [mut mini]) = Machines::with(["mini"]);
    git(&mini.clone, &["branch", "-m", "main", "mine"]);
    let new = machines.commit("one");
    machines.step();
    let expected = FastForward::Stayed {
        reason: Reason::NoBranch,
        // There is nothing here to compare it with.
        behind: 2,
    };
    assert_eq!(mini.get(), expected);
    assert_eq!(mini.at("hub/main"), new);
    machines.step();
    assert!(machines.place_of("mini").1);
}

/// A branch name with shell characters still reaches Git as one word in the advice.
#[test]
fn a_branch_with_shell_characters_is_quoted_in_the_reset_advice() {
    let ordinary = NotFollowed {
        branch: "main".to_string(),
        code: not_followed::REWRITTEN.to_string(),
        reason: String::new(),
    };
    assert_eq!(
        not_followed_text(&ordinary, "mini").advice.to_string(),
        "on mini run `git reset --keep hub/main` if you need none of the old commits"
    );

    const SPECIAL: [&str; 4] = ["fix\"x", "a$b", "a;b", "it's"];
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).expect("mkdir");
    let git = |args: &[&str]| crate::service::bundle::tests::git(&repo, args);
    git(&["init", "-q", "-b", "main"]);
    crate::service::bundle::tests::identify(&repo);
    let old = crate::service::bundle::tests::commit(&repo, "one");
    crate::service::bundle::tests::commit(&repo, "two");
    for branch in SPECIAL {
        git(&["update-ref", &format!("refs/remotes/hub/{branch}"), &old]);
    }
    for branch in SPECIAL {
        let not_followed = NotFollowed {
            branch: branch.to_string(),
            code: not_followed::REWRITTEN.to_string(),
            reason: String::new(),
        };
        let advice = not_followed_text(&not_followed, "mini").advice.to_string();
        let command = advice
            .split('`')
            .nth(1)
            .unwrap_or_else(|| panic!("no command in {advice}"));
        shell(&repo, command);
    }
}
