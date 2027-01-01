use super::*;

use std::process::{Child, Stdio};
use std::time::Instant;

use rustix::process::{Signal, kill_process};

use super::super::room::tests::{follow_with, times_in, write_a_lot_and_fail};
use super::super::tests::{Machines, assert_stays, at, filter_until, state, status};
use super::super::{FastForward, fast_forward, look, note_in, note_of_interruption};
use crate::process::{assert_gone, pid_in, with_enough_time};
use crate::service::bundle::tests::{commit, git, path};
use crate::service::held_branch::NoAnswer;
use crate::service::held_branch::tests::use_git;
use crate::test_fake::write_fake;
use crate::test_script::while_test_runs;

/// The repository where [`a_process_that_follows`] is to follow.
const FOLLOWS_IN: &str = "SCRUM_TEST_FOLLOWS_IN";

/// Only keeps a broken test from waiting forever; the process writes the file as soon as it
/// gets there, which can take a while on a busy machine.
const HANG_GUARD: Duration = Duration::from_secs(120);

/// Not a test of its own, but the process that the others kill.
#[test]
fn a_process_that_follows() {
    if let Some(repo) = std::env::var_os(FOLLOWS_IN) {
        let _ = fast_forward(Path::new(&repo), "main");
    }
}

/// How far an attempt has got when it is killed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Moment {
    /// Git has the locks and has not said so yet.
    Locking,
    NothingWritten,
    HalfWritten,
    /// The old `first` is gone, and the new one is not there yet.
    Replacing,
    /// The files, but not the index.
    FilesWritten,
    AllWritten,
    BranchMoved,
    /// It is putting back what an earlier one has left, and some old files are not there.
    PuttingBack,
    /// The same, and all are there again.
    PutBack,
}

const MOMENTS: [Moment; 5] = [
    Moment::NothingWritten,
    Moment::HalfWritten,
    Moment::FilesWritten,
    Moment::AllWritten,
    Moment::BranchMoved,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Killed {
    /// The Git that it has started goes on.
    Alone(Signal),
    /// Everything at once, as if the computer went off.
    WithGit,
}

/// Another process that follows. It does not outlive the test, also if that fails.
struct Follower(Child);

impl Drop for Follower {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Have another process follow, and kill it at this `moment`, which is about `checkout`.
fn kill_at(machines: &Machines, checkout: &Path, moment: Moment, killed: Killed) {
    let stopped = machines.file("stopped");
    let _ = fs::remove_file(&stopped);
    let mut which = Command::new("sh");
    let real = process::output(which.args(["-c", "command -v git"])).expect("run sh");
    let real = String::from_utf8(real.stdout).expect("utf8");
    let test_runs = while_test_runs(machines.dir.path());
    // Git writes the others before this one, and the first of them is not complete. It would wait
    // until the test ends.
    let first = match moment {
        Moment::Replacing => "rm first",
        _ => "printf 'chan' >first",
    };
    let half = format!(
        "{first}\necho $$ >'{}'\ntouch '{}'\n\
         while {test_runs}; do sleep 0.05; done\nexit 1",
        machines.file("filter-pid").display(),
        stopped.display(),
    );
    if matches!(moment, Moment::HalfWritten | Moment::Replacing) {
        filter_until(machines, checkout, &stopped, &half);
    }
    // Everything else stops in the Git that it starts, and that ends with it.
    let bin = machines.file("bin");
    fs::create_dir_all(&bin).expect("mkdir");
    let script = format!(
        r#"#!/bin/sh
git='{real}'
stop() {{
  touch '{stopped}'
  while kill -0 $PPID 2>/dev/null && {test_runs}; do sleep 0.05; done
  exit 1
}}
is_here() {{ [ -z "$GIT_WORK_TREE" ] && [ "$3" = '{checkout}' ]; }}
[ ! -e '{stopped}' ] || exec "$git" "$@"
case "{moment:?}: $* " in
  "Locking: "*" update-ref "*" --stdin "*)
    {{ head -n 3; until [ -e '{head_lock}' ]; do {test_runs} || break; sleep 0.01; done; stop; }} |
      "$git" "$@" >/dev/null
    exit ;;
  "NothingWritten: "*" read-tree -m -u "*) is_here "$@" && stop ;;
  "FilesWritten: "*" read-tree -m -u "*) is_here "$@" && "$git" "$@" && stop ;;
  "AllWritten: "*" update-ref "*" --stdin "*)
    {{ head -n 3; read -r commit; stop; }} | "$git" "$@"
    exit ;;
  "BranchMoved: "*" update-ref "*" --stdin "*) "$git" "$@" >/dev/null && stop ;;
  "PuttingBack: "*" checkout-index "*) stop ;;
  "PutBack: "*" status "*" --ignored "*) is_here "$@" && stop ;;
esac
exec "$git" "$@"
"#,
        real = real.trim(),
        stopped = stopped.display(),
        checkout = checkout.display(),
        head_lock = git_dir(checkout).join("HEAD.lock").display(),
    );
    write_fake(bin.join("git"), script);

    let mut follow = Command::new(std::env::current_exe().expect("this program"));
    let (_, module) = module_path!().split_once("::").expect("a module");
    follow.args([&*format!("{module}::a_process_that_follows"), "--exact"]);
    let paths = std::env::var("PATH").expect("a path");
    follow.env("PATH", format!("{}:{paths}", path(&bin)));
    follow.env(FOLLOWS_IN, &machines.here);
    follow.stdout(Stdio::null()).stderr(Stdio::null());
    let mut follow = Follower(process::spawn(&mut follow).expect("run this program"));
    let deadline = Instant::now() + HANG_GUARD;
    while !stopped.exists() {
        let ended = follow.0.try_wait().expect("wait");
        assert!(ended.is_none(), "{moment:?}: it did not stop");
        assert!(Instant::now() < deadline, "{moment:?}: it takes too long");
        thread::sleep(Duration::from_millis(10));
    }
    if moment == Moment::Replacing {
        // A filter takes a while, such as that of Git LFS, and the attempt says that it is alive.
        let record = record_in(&git_dir(checkout));
        let date = |path: &Path| {
            path.metadata()
                .expect("metadata")
                .modified()
                .expect("a date")
        };
        while date(&record) <= date(checkout) {
            assert!(Instant::now() < deadline, "{moment:?}: it does not say so");
            thread::sleep(Duration::from_millis(10));
        }
    }
    let pid = Pid::from_child(&follow.0);
    match killed {
        Killed::Alone(signal) => kill_process(pid, signal).expect("kill it"),
        Killed::WithGit => {
            // Nobody is to notice that another one is gone already.
            let mut all = vec![pid];
            let mut next = 0;
            while let Some(parent) = all.get(next).copied() {
                let _ = kill_process(parent, Signal::STOP);
                all.extend(children_of(parent));
                next += 1;
            }
            // Children first: without its parent, the process group of a stopped Git is orphaned, so
            // the system wakes it with SIGHUP and SIGCONT, and Git would still remove its locks.
            for pid in all.into_iter().rev() {
                let _ = kill_process(pid, Signal::KILL);
            }
        }
    }
    let deadline = Instant::now() + HANG_GUARD;
    while follow.0.try_wait().expect("wait").is_none() {
        assert!(
            Instant::now() < deadline,
            "{moment:?}: the process did not end after {killed:?} within {HANG_GUARD:?}"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

fn children_of(parent: Pid) -> Vec<Pid> {
    let list = process::output(Command::new("ps").args(["-axo", "pid=,ppid="])).expect("run ps");
    let list = String::from_utf8(list.stdout).expect("utf8");
    let number = parent.as_raw_nonzero().to_string();
    let pairs = list
        .lines()
        .filter_map(|line| line.trim().split_once(' '))
        .filter(|(_, parent)| parent.trim() == number);
    pairs
        .filter_map(|(pid, _)| Pid::from_raw(pid.parse().ok()?))
        .collect()
}

/// The next attempt, which waits for `limit` before it removes the locks of a Git that was killed.
/// `None` if that is not long enough for the Git of this computer.
fn follow_within(machines: &Machines, limit: Duration) -> Option<FastForward> {
    let _git = use_git(machines.dir.path(), "#!/bin/sh\nexec git \"$@\"\n", limit);
    match fast_forward(&machines.here, "main") {
        Err(error) if error.is::<NoAnswer>() => None,
        outcome => Some(outcome.expect("fast-forward")),
    }
}

fn git_dir(checkout: &Path) -> PathBuf {
    git(checkout, &["rev-parse", "--absolute-git-dir"]).into()
}

/// The names of all that an attempt can leave in the directories of Git.
fn left_over(checkout: &Path) -> Vec<String> {
    let own = git_dir(checkout);
    let common = own.join(git(checkout, &["rev-parse", "--git-common-dir"]));
    let mut names = Vec::new();
    for directory in [own.join("refs/heads"), common.join("refs/heads"), own] {
        for entry in fs::read_dir(directory).into_iter().flatten() {
            let name = entry.expect("entry").file_name();
            let name = name.into_string().expect("utf8");
            if name.starts_with("scrum-") || name.ends_with(".lock") {
                names.push(name);
            }
        }
    }
    names.sort();
    names.dedup();
    names
}

fn read(checkout: &Path, name: &str) -> Option<String> {
    fs::read_to_string(checkout.join(name)).ok()
}

/// Everything is as in the new commit, and nothing is left.
fn assert_followed(checkout: &Path, new: &str, name: &str) {
    assert_eq!(at(checkout, "refs/heads/main"), new, "{name}");
    assert_eq!(at(checkout, "HEAD"), new, "{name}");
    assert_eq!(status(checkout), "?? notes", "{name}");
    assert_eq!(read(checkout, "first").as_deref(), Some("changed there"));
    assert_eq!(read(checkout, "notes").as_deref(), Some("mine"));
    assert_eq!(read(checkout, "goes"), None, "{name}");
    assert_eq!(left_over(checkout), [] as [String; 0], "{name}");
}

fn the_next_attempt_follows(moments: &[Moment], killed: Killed) {
    for (index, moment) in moments.iter().copied().enumerate() {
        let name = format!("{moment:?} {killed:?}");
        with_enough_time(|limit| {
            let machines = Machines::new();
            let checkout = machines.checkout(index % 2 == 1);
            fs::write(checkout.join("notes"), "mine").expect("write");
            let new = machines.merge_there();
            kill_at(&machines, &checkout, moment, killed);

            let left = left_over(&checkout);
            let has_record = left.contains(&"scrum-follow".to_string());
            assert_eq!(has_record, moment != Moment::Locking, "{name}");
            if killed == Killed::WithGit && moment != Moment::BranchMoved {
                let locks = ["HEAD.lock", "main.lock"].map(str::to_string);
                assert!(locks.iter().all(|it| left.contains(it)), "{name}: {left:?}");
            }
            let is_index_locked = !matches!(
                moment,
                Moment::Locking | Moment::AllWritten | Moment::BranchMoved
            );
            let has_lock = left.contains(&"index.lock".to_string());
            assert_eq!(has_lock, is_index_locked, "{name}");
            let expected = match moment {
                Moment::BranchMoved => FastForward::Unchanged,
                _ => FastForward::Advanced(2),
            };
            let looks = look(&machines.here, "main").expect("look");
            assert_eq!(looks, expected, "{name}");

            let outcome = follow_within(&machines, limit)?;

            assert_eq!(outcome, expected, "{name}");
            assert_followed(&checkout, &new, &name);
            if matches!(moment, Moment::HalfWritten | Moment::Replacing) {
                // It would have gone on until the test ends.
                assert_gone(pid_in(&machines.file("filter-pid")).expect("a filter"));
            }
            Some(())
        });
    }
}

#[test]
fn a_process_that_was_told_to_end_makes_no_difference() {
    the_next_attempt_follows(&MOMENTS, Killed::Alone(Signal::TERM));
}

#[test]
fn a_process_that_was_killed_makes_no_difference() {
    the_next_attempt_follows(&MOMENTS, Killed::Alone(Signal::KILL));
}

#[test]
fn a_computer_that_went_off_makes_no_difference() {
    the_next_attempt_follows(&MOMENTS, Killed::WithGit);
}

/// Nobody had written down which locks they are.
#[test]
fn the_locks_of_an_attempt_that_had_just_got_them_are_removed() {
    the_next_attempt_follows(&[Moment::Locking], Killed::WithGit);
}

/// It looks as if the human had deleted it, but the attempt was alive after that.
#[test]
fn a_file_that_git_was_replacing_comes_back() {
    the_next_attempt_follows(&[Moment::Replacing], Killed::WithGit);
}

/// Git has written the index by then, and nothing else tells how far it had got.
#[test]
fn a_file_that_is_gone_in_the_new_commit_comes_back_if_there_is_no_other() {
    let machines = Machines::new();
    let here = &machines.here;
    git(&machines.main_machine, &["rm", "-q", "goes"]);
    git(&machines.main_machine, &["commit", "-q", "-m", "gone"]);
    let new = machines.send();
    kill_at(
        &machines,
        here,
        Moment::FilesWritten,
        Killed::Alone(Signal::KILL),
    );
    assert_eq!(read(here, "goes"), None);

    assert_eq!(machines.follow(), FastForward::Advanced(1));

    assert_eq!(at(here, "HEAD"), new);
    assert_eq!(status(here), "");
}

/// Delete one file and empty another one after the interruption, which is the last of these. Only
/// what is certainly from Git is put back.
fn what_the_human_removes_stays_removed(
    moments: &[Moment],
    killed: Killed,
    deleted: Option<&str>,
    emptied: Option<&str>,
) {
    with_enough_time(|limit| {
        let machines = Machines::new();
        let here = &machines.here;
        machines.merge_there();
        for moment in moments {
            kill_at(&machines, here, *moment, killed);
        }
        if let Some(deleted) = deleted {
            fs::remove_file(here.join(deleted)).expect("remove");
        }
        if let Some(emptied) = emptied {
            fs::write(here.join(emptied), "").expect("write");
        }

        let outcome = follow_within(&machines, limit)?;

        assert!(
            deleted.is_none_or(|it| !here.join(it).exists()),
            "it is back"
        );
        assert!(emptied.is_none_or(|it| read(here, it).as_deref() == Some("")));
        let files: Vec<&str> = [emptied, deleted].into_iter().flatten().collect();
        let reason = interrupted(here, &machines.first, &files);
        assert_eq!(outcome, FastForward::Stayed { reason, behind: 2 });
        // All the others are as they were.
        let text = status(here);
        assert_eq!(text.lines().count(), files.len(), "{text}");
        assert_eq!(at(here, "main"), machines.first);
        assert!(!record_in(&git_dir(here)).exists());
        Some(())
    });
}

#[test]
fn what_the_human_removes_before_git_has_written_stays_removed() {
    let (moment, files) = (Moment::NothingWritten, (Some("goes"), Some("first")));
    what_the_human_removes_stays_removed(&[moment], Killed::WithGit, files.0, files.1);
}

#[test]
fn what_the_human_deletes_while_git_goes_on_stays_deleted() {
    let killed = Killed::Alone(Signal::KILL);
    what_the_human_removes_stays_removed(&[Moment::HalfWritten], killed, Some("first"), None);
}

#[test]
fn what_the_human_empties_after_the_computer_went_off_stays_empty() {
    let killed = Killed::WithGit;
    what_the_human_removes_stays_removed(&[Moment::HalfWritten], killed, None, Some("first"));
}

#[test]
fn what_the_human_deletes_when_all_was_written_stays_deleted() {
    let killed = Killed::Alone(Signal::KILL);
    what_the_human_removes_stays_removed(&[Moment::AllWritten], killed, Some("first"), None);
}

/// Git had removed both files, and the attempt after that has put them back before it was killed
/// as well. This can take more than a second, because it is about two processes that are killed.
#[test]
fn what_the_human_removes_once_it_was_put_back_stays_removed() {
    let (moments, files) = (
        [Moment::Replacing, Moment::PutBack],
        (Some("goes"), Some("first")),
    );
    let killed = Killed::Alone(Signal::KILL);
    what_the_human_removes_stays_removed(&moments, killed, files.0, files.1);
}

/// Nothing can be put back without the new files, and they can be very large. This can take more
/// than a second, because a process is killed and it is tried three times after that.
#[test]
fn an_attempt_that_was_interrupted_waits_for_room_as_well() {
    let machines = Machines::new();
    let here = &machines.here;
    let new = machines.merge_there();
    let killed = Killed::Alone(Signal::KILL);
    kill_at(&machines, here, Moment::NothingWritten, killed);
    let log = write_a_lot_and_fail(&machines);

    for _ in 0..2 {
        let error = follow_with(&machines, 20_000_000).expect_err("the disk is full");
        let text = format!("{error:#}");
        assert!(text.contains("interrupted: the disk of"), "{text}");
    }
    assert_eq!(times_in(&log), 1);

    fs::remove_file(here.join(".git/info/attributes")).expect("remove");
    let outcome = follow_with(&machines, 40_000_000).expect("there is room");
    assert_eq!(outcome, FastForward::Advanced(2));
    assert_eq!(at(here, "HEAD"), new);
    assert_eq!(status(here), "");
    assert_eq!(left_over(here), [] as [String; 0]);
}

/// A commit there in which `first` is empty, and a new file as well.
fn empty_there(machines: &Machines) -> String {
    let there = &machines.main_machine;
    for name in ["first", "empty"] {
        fs::write(there.join(name), "").expect("write");
    }
    git(there, &["add", "."]);
    git(there, &["commit", "-q", "-m", "empty"]);
    machines.send()
}

#[test]
fn what_the_human_empties_stays_empty_also_if_it_is_empty_in_the_new_commit() {
    let machines = Machines::new();
    let here = &machines.here;
    empty_there(&machines);
    let killed = Killed::Alone(Signal::KILL);
    kill_at(&machines, here, Moment::NothingWritten, killed);
    fs::write(here.join("first"), "").expect("write");
    // So the branch does not follow, which would make it empty too.
    fs::write(here.join("goes"), "mine").expect("write");

    let outcome = machines.follow();

    assert_eq!(read(here, "first").as_deref(), Some(""));
    let reason = interrupted(here, &machines.first, &["first"]);
    assert_eq!(outcome, FastForward::Stayed { reason, behind: 1 });
}

/// Git went on after the last sign of the attempt, and only its index says for how long.
#[test]
fn an_empty_file_that_git_has_written_is_not_taken_for_one_of_the_human() {
    let machines = Machines::new();
    let here = &machines.here;
    let new = empty_there(&machines);
    let killed = Killed::Alone(Signal::KILL);
    kill_at(&machines, here, Moment::FilesWritten, killed);
    assert_eq!(read(here, "empty").as_deref(), Some(""));

    assert_eq!(machines.follow(), FastForward::Advanced(1));

    assert_eq!(at(here, "HEAD"), new);
    assert_eq!(status(here), "");
}

#[test]
fn a_file_that_the_human_has_deleted_can_be_brought_back() {
    let machines = Machines::new();
    let here = &machines.here;
    let new = machines.merge_there();
    kill_at(
        &machines,
        here,
        Moment::FilesWritten,
        Killed::Alone(Signal::KILL),
    );
    fs::remove_file(here.join("first")).expect("remove");
    let FastForward::Stayed { reason, .. } = machines.follow() else {
        panic!("it has followed");
    };
    assert!(reason.to_string().contains("first"), "{reason}");

    git(here, &["checkout", "-q", "--", "first"]);

    assert_eq!(machines.follow(), FastForward::Advanced(2));
    assert_eq!(at(here, "HEAD"), new);
    assert_eq!(status(here), "");
    assert_eq!(left_over(here), [] as [String; 0]);
}

#[test]
fn an_attempt_that_is_killed_while_it_puts_back_makes_no_difference() {
    with_enough_time(|limit| {
        let machines = Machines::new();
        let here = &machines.here;
        fs::write(here.join("notes"), "mine").expect("write");
        let new = machines.merge_there();
        for moment in [Moment::HalfWritten, Moment::PuttingBack, Moment::PutBack] {
            kill_at(&machines, here, moment, Killed::Alone(Signal::KILL));
            assert_eq!(at(here, "main"), machines.first);
        }

        assert_eq!(follow_within(&machines, limit)?, FastForward::Advanced(2));

        assert_followed(here, &new, "twice");
        Some(())
    });
}

/// `main` is checked out here and in a second checkout, where the attempt is killed. The first
/// one is finished by then.
#[test]
fn every_checkout_is_put_back_and_follows() {
    for moment in [Moment::HalfWritten, Moment::BranchMoved] {
        for has_change in [false, true] {
            let machines = Machines::new();
            let here = &machines.here;
            let second = machines.file("second");
            let add = ["worktree", "add", "-q", "--force", path(&second), "main"];
            git(here, &add);
            for checkout in [here, &second] {
                fs::write(checkout.join("notes"), "mine").expect("write");
            }
            let new = machines.merge_there();
            let before = state(&second);
            kill_at(&machines, &second, moment, Killed::Alone(Signal::KILL));
            for checkout in [here, &second] {
                assert_eq!(read(checkout, "goes"), None);
                assert!(record_in(&git_dir(checkout)).exists());
            }
            if !has_change {
                let expected = match moment {
                    Moment::BranchMoved => FastForward::Unchanged,
                    _ => FastForward::Advanced(2),
                };
                assert_eq!(machines.follow(), expected);
                assert_followed(here, &new, "first");
                assert_followed(&second, &new, "second");
                continue;
            }

            fs::write(here.join("first"), "changed there, and mine").expect("write");
            let outcome = machines.follow();
            let kept = read(here, "first");
            assert_eq!(kept.as_deref(), Some("changed there, and mine"));
            if moment == Moment::BranchMoved {
                // It has nothing to do with that attempt.
                assert_eq!(outcome, FastForward::Unchanged);
                assert_eq!(status(here), " M first\n?? notes");
                assert_eq!(left_over(here), [] as [String; 0]);
                assert_followed(&second, &new, "second");
                continue;
            }
            let reason = interrupted(here, &machines.first, &["first"]);
            assert_eq!(outcome, FastForward::Stayed { reason, behind: 2 });
            assert_eq!(status(here), " M first\n?? notes");
            assert_eq!(state(&second), before);
        }
    }
}

fn interrupted(checkout: &Path, old: &str, files: &[&str]) -> Reason {
    Reason::Interrupted {
        checkout: checkout.to_path_buf(),
        files: files.iter().map(PathBuf::from).collect(),
        note: note_of_interruption(&git_dir(checkout), old),
    }
}

#[test]
fn what_the_human_changes_after_the_interruption_is_kept_and_named() {
    let machines = Machines::new();
    let here = &machines.here;
    let new = machines.merge_there();
    kill_at(&machines, here, Moment::HalfWritten, Killed::WithGit);
    // What Git has written, what it has removed, and where it has not been.
    let changes = [
        ("first", "changed there, and mine"),
        ("directory/[new].log", "new there, and mine"),
        ("goes", "mine"),
        ("third", "mine"),
        (".gitignore", "*.log\nmine\n"),
    ];
    for (name, content) in changes {
        fs::write(here.join(name), content).expect("write");
    }
    assert!(here.join("script").exists());

    let outcome = with_enough_time(|limit| follow_within(&machines, limit));

    let named = ["directory/[new].log", "first", "goes", "third"];
    let FastForward::Stayed { reason, behind: 2 } = &outcome else {
        panic!("{outcome:?}");
    };
    let Reason::Interrupted { files, .. } = reason else {
        panic!("{reason}");
    };
    let mut files = files.clone();
    files.sort();
    assert_eq!(files, named.map(PathBuf::from));
    let text = reason.to_string();
    assert!(named.iter().all(|name| text.contains(name)), "{text}");
    for (name, content) in changes {
        assert_eq!(read(here, name).as_deref(), Some(content));
    }
    // What is only from Git is gone.
    assert!(!here.join("script").exists());
    assert_eq!(at(here, "main"), machines.first);
    assert_stays(&machines, here, reason, 2);

    // They care for one after the other.
    git(here, &["checkout", "-q", "first", ".gitignore"]);
    fs::remove_file(here.join("third")).expect("remove");
    let FastForward::Stayed { reason, .. } = machines.follow() else {
        panic!("two are left");
    };
    let Reason::Interrupted { files, .. } = reason else {
        panic!("{reason}");
    };
    assert_eq!(files.len(), 2, "{files:?}");
    git(here, &["stash", "push", "-q", "--all"]);
    assert_eq!(machines.follow(), FastForward::Advanced(2));
    assert_eq!(at(here, "HEAD"), new);
    assert_eq!(status(here), "");
    assert_eq!(left_over(here), [] as [String; 0]);
}

/// They have removed the lock of the index, as Git tells them to.
#[test]
fn what_the_human_stages_after_the_interruption_stays_staged() {
    for moment in [Moment::HalfWritten, Moment::AllWritten] {
        let machines = Machines::new();
        let here = &machines.here;
        machines.merge_there();
        kill_at(&machines, here, moment, Killed::Alone(Signal::KILL));
        // Another process may still be writing, but not to this one.
        let _ = fs::remove_file(here.join(".git/index.lock"));
        fs::write(here.join("first"), "mine").expect("write");
        git(here, &["add", "first"]);

        let outcome = machines.follow();

        assert_eq!(git(here, &["show", ":first"]), "mine", "{moment:?}");
        assert_eq!(read(here, "first").as_deref(), Some("mine"));
        let FastForward::Stayed { reason, behind: 2 } = outcome else {
            panic!("{outcome:?}");
        };
        if moment == Moment::HalfWritten {
            assert_eq!(reason, interrupted(here, &machines.first, &["first"]));
            assert_eq!(status(here), "M  first");
        } else {
            // The index is the new one, and the files fit it.
            let is_named = matches!(&reason, Reason::Interrupted { files, .. } if files.len() == 5);
            assert!(is_named, "{reason}");
            assert!(here.join("third").exists());
        }
        assert_stays(&machines, here, &reason, 2);
    }
}

/// Old files would look like changes of the human there.
#[test]
fn no_old_files_are_written_if_the_branch_was_moved_after_the_interruption() {
    type Move = fn(&Path);
    let moves: [(&str, Move); 4] = [
        ("a commit", |here| {
            fs::write(here.join("mine"), "mine").expect("write");
            git(here, &["add", "mine"]);
            git(here, &["commit", "-q", "-m", "mine"]);
        }),
        ("only the branch", |here| {
            git(here, &["update-ref", "refs/heads/main", "main~1"]);
        }),
        ("the new commit", |here| {
            git(here, &["update-ref", "refs/heads/main", "hub/main"]);
        }),
        ("everything", |here| {
            git(here, &["reset", "-q", "--hard", "main~1"]);
        }),
    ];
    for (name, go) in moves {
        let machines = Machines::new();
        let here = &machines.here;
        machines.merge_there();
        kill_at(
            &machines,
            here,
            Moment::HalfWritten,
            Killed::Alone(Signal::KILL),
        );
        // The Git that is still there keeps the branch until it has noticed.
        let branch = here.join(".git/refs/heads/main.lock");
        let deadline = Instant::now() + HANG_GUARD;
        while branch.exists() {
            assert!(Instant::now() < deadline, "it is still locked");
            thread::sleep(Duration::from_millis(10));
        }
        fs::remove_file(here.join(".git/index.lock")).expect("remove");
        go(here);
        let tip = at(here, "main");
        let first = read(here, "first");

        let outcome = machines.follow();

        let tip_now = at(here, "main");
        assert!(!record_in(&here.join(".git")).exists(), "{name}");
        match name {
            "a commit" => {
                let reason = Reason::OwnCommits(1);
                assert_eq!(outcome, FastForward::Stayed { reason, behind: 2 });
            }
            "only the branch" => {
                let FastForward::Stayed { reason, .. } = outcome else {
                    panic!("{outcome:?}");
                };
                let names = |file: &&str| reason.to_string().contains(*file);
                assert!(matches!(reason, Reason::Interrupted { .. }), "{reason}");
                assert!(["first", "script"].iter().all(names), "{reason}");
            }
            "the new commit" => assert_eq!(outcome, FastForward::Unchanged),
            _ => {
                // What Git did not track stays, and has to go before the branch can follow.
                let FastForward::Stayed { reason, .. } = outcome else {
                    panic!("{outcome:?}");
                };
                let files = ["directory/[new].log", "script"];
                assert_eq!(reason, interrupted(here, &tip, &files));
                git(here, &["clean", "-q", "-fdx"]);
                assert!(matches!(machines.follow(), FastForward::Advanced(_)));
                assert_eq!(read(here, "first").as_deref(), Some("changed there"));
                assert_eq!(status(here), "");
                assert_eq!(left_over(here), [] as [String; 0]);
                continue;
            }
        }
        assert_eq!(tip_now, tip, "{name}");
        assert_eq!(read(here, "first"), first, "{name}");
        assert_eq!(first.as_deref(), Some("chan"), "{name}");
        assert_eq!(read(here, "goes"), None, "{name}");
    }
}

/// It is still at the old commit there.
#[test]
fn the_old_files_come_back_on_another_branch_at_the_same_commit() {
    let machines = Machines::new();
    let here = &machines.here;
    let new = machines.merge_there();
    let before = everything(here);
    kill_at(
        &machines,
        here,
        Moment::HalfWritten,
        Killed::Alone(Signal::KILL),
    );
    fs::remove_file(here.join(".git/index.lock")).expect("remove");
    git(here, &["symbolic-ref", "HEAD", "refs/heads/mine"]);
    git(here, &["update-ref", "refs/heads/mine", &machines.first]);

    assert_eq!(machines.follow(), FastForward::Advanced(2));

    assert_eq!(everything(here), before);
    assert_eq!(at(here, "HEAD"), machines.first);
    assert_eq!(at(here, "main"), new);
    assert_eq!(left_over(here), [] as [String; 0]);
}

/// The names and the contents.
fn everything(checkout: &Path) -> Vec<(String, Option<String>)> {
    let list = ["ls-files", "--cached", "--others"];
    let list = git(checkout, &list);
    let mut files: Vec<_> = list
        .lines()
        .map(|name| (name.to_string(), read(checkout, name)))
        .collect();
    files.dedup();
    files
}

#[test]
fn a_record_that_cannot_be_read_changes_no_file_and_is_named() {
    type Damage = fn(&[u8]) -> Vec<u8>;
    let damages: [(&str, Damage); 4] = [
        ("empty", |_| Vec::new()),
        ("not complete", |record| record[..record.len() / 2].to_vec()),
        ("changed", |record| {
            let place = record.len() / 2;
            [&record[..place], b"x", &record[place + 1..]].concat()
        }),
        ("another version", |record| {
            let rest = &record[FORMAT.len()..];
            [&b"herdr-scrum follow 9"[..], rest].concat()
        }),
    ];
    for (name, damage) in damages {
        let machines = Machines::new();
        let here = &machines.here;
        let new = machines.merge_there();
        kill_at(&machines, here, Moment::HalfWritten, Killed::WithGit);
        let record = record_in(&here.join(".git"));
        let content = damage(&fs::read(&record).expect("read"));
        // The lock of the index is the same file.
        fs::write(&record, content).expect("write");
        // They have a record of their own, but that waits for a while.
        for lock in ["HEAD.lock", "refs/heads/main.lock"] {
            fs::remove_file(here.join(".git").join(lock)).expect("remove");
        }

        let reason = Reason::LostRecord {
            checkout: here.clone(),
            files: Vec::new(),
            record: record.clone(),
        };
        assert_stays(&machines, here, &reason, 2);
        assert!(reason.to_string().contains(path(&record)), "{reason}");
        assert_eq!(look(here, "main").expect("look"), machines.follow());
        assert_eq!(read(here, "first").as_deref(), Some("chan"), "{name}");

        // Git does not remove what it does not know.
        git(here, &["reset", "-q", "--hard"]);
        let FastForward::Stayed { reason, .. } = machines.follow() else {
            panic!("{name}: new files are left");
        };
        let is_named = matches!(&reason, Reason::LostRecord { files, .. } if !files.is_empty());
        assert!(is_named, "{reason}");
        assert!(reason.to_string().contains("script"), "{reason}");
        git(here, &["clean", "-q", "-fdx"]);
        assert_eq!(machines.follow(), FastForward::Advanced(2), "{name}");
        assert_eq!(at(here, "HEAD"), new);
        assert_eq!(status(here), "");
        assert_eq!(left_over(here), [] as [String; 0], "{name}");
    }
}

/// Nobody else can be meant by it, but it is in nobody's way.
#[test]
fn a_damaged_record_is_removed_if_nothing_has_changed() {
    let machines = Machines::new();
    let record = record_in(&machines.here.join(".git"));
    fs::write(&record, "damaged").expect("write");
    machines.merge_there();
    assert_eq!(machines.follow(), FastForward::Advanced(2));
    assert_eq!(left_over(&machines.here), [] as [String; 0]);
}

/// The branch that follows now is another one.
#[test]
fn what_an_attempt_for_another_branch_has_left_is_in_nobodys_way() {
    let machines = Machines::new();
    let checkout = machines.worktree();
    machines.merge_there();
    kill_at(
        &machines,
        &checkout,
        Moment::HalfWritten,
        Killed::Alone(Signal::KILL),
    );
    let here = &machines.here;
    let new = at(here, "hub/main");
    git(here, &["update-ref", "refs/remotes/hub/mine", &new]);

    let outcome = fast_forward(here, "mine").expect("fast-forward");

    assert_eq!(outcome, FastForward::Advanced(2));
    assert_eq!(at(here, "HEAD"), new);
    // It was put back on the way.
    assert_eq!(at(&checkout, "HEAD"), machines.first);
    assert_eq!(status(&checkout), "");
    assert_eq!(left_over(&checkout), [] as [String; 0]);
}

#[test]
fn a_lock_that_is_not_from_the_attempt_stays() {
    let machines = Machines::new();
    let here = &machines.here;
    machines.merge_there();
    kill_at(&machines, here, Moment::HalfWritten, Killed::WithGit);
    let git_dir = here.join(".git");
    let locks = ["HEAD.lock", "index.lock", "refs/heads/main.lock"].map(|it| git_dir.join(it));
    for lock in &locks {
        // The new one first, so that it cannot get the number of the old one.
        let new = lock.with_extension("other");
        fs::write(&new, "").expect("write");
        fs::rename(&new, lock).expect("rename");
    }
    let before = read(here, "first");

    fast_forward(here, "main").expect_err("it is locked");

    assert!(locks.iter().all(|lock| lock.exists()));
    assert_eq!(read(here, "first"), before);
    assert!(record_in(&git_dir).exists());
    for lock in &locks {
        fs::remove_file(lock).expect("remove");
    }
    assert_eq!(machines.follow(), FastForward::Advanced(2));
    assert_eq!(left_over(here), [] as [String; 0]);
}

/// A record as an attempt writes it, for files with all kinds of names.
fn written(machines: &Machines) -> (Vec<u8>, Vec<PathBuf>) {
    let here = &machines.here;
    let git_dir = here.join(".git");
    let step = Step::find(here, "main").expect("look").expect("a step");
    let changed: Vec<PathBuf> = ["first", "end of line\nend 1", "gone"]
        .map(Into::into)
        .into();
    let added: Vec<PathBuf> = ["new/ä b/file", "file: x"].map(Into::into).into();
    let files = OldFiles::look(here, (&changed, &added), here);
    let lock = git_dir.join("a lock");
    fs::write(&lock, "").expect("write");
    let locks = [LockFile::at(lock).expect("a lock")];
    let record = Record::begin(&git_dir, &step, &files, &locks).expect("write");
    let content = fs::read(record.mark()).expect("read");
    record.remove();
    (content, [changed, added].concat())
}

#[test]
fn a_record_says_the_same_when_it_is_read() {
    let machines = Machines::new();
    let new = machines.merge_there();
    let (content, paths) = written(&machines);
    let attempt = Attempt::parse(&content).expect("a record");
    assert_eq!(attempt.reference, "refs/heads/main");
    assert_eq!([&attempt.old, &attempt.new], [&machines.first, &new]);
    assert_eq!(attempt.files.paths(), paths);
    assert!(attempt.locks[0].is_there());
    fs::write(&attempt.locks[0].path, "another").expect("write");
    assert!(!attempt.locks[0].is_there());
    assert_eq!((attempt.writer, attempt.is_written), (None, false));

    let more = [&content[..], b"writer 4711\0written\0"].concat();
    let later = Attempt::parse(&more).expect("a record");
    assert_eq!(
        (later.writer, later.is_written),
        (Pid::from_raw(4711), true)
    );
    assert_eq!(later.over, None);
    let found =
        b"over, alive until 12 34 finished\0lost a\nb\0lost c\0back a\nb\0over, alive until 56 78\0";
    let over = Attempt::parse(&[&more[..], found].concat()).expect("a record");
    // The first one who looks is the only one who can tell.
    assert_eq!(over.over, Some(((12, 34), true)));
    assert_eq!(over.lost, HashSet::from(["a\nb".into(), "c".into()]));
    assert_eq!(over.back, HashSet::from(["a\nb".into()]));
    // Its process was killed while it wrote the last entry.
    let torn = Attempt::parse(&more[..content.len() + 9]).expect("a record");
    assert_eq!((torn.writer, torn.is_written), (None, false));

    for length in 0..content.len() {
        assert_eq!(Attempt::parse(&content[..length]), None, "{length}");
    }
    for place in 0..content.len() {
        let mut damaged = content.clone();
        damaged[place] ^= 1;
        assert_eq!(Attempt::parse(&damaged), None, "{place}");
    }
}

/// The notes of [`Reason::HalfWritten`] come first: their advice is the more exact one.
#[test]
fn both_kinds_of_notes_are_gone_once_the_branch_has_followed() {
    let machines = Machines::new();
    let here = &machines.here;
    machines.merge_there();
    let git_dir = here.join(".git");
    for note in [note_in, note_of_interruption] {
        fs::write(note(&git_dir, &machines.first), ":(literal)first\0").expect("write");
    }
    fs::write(here.join("first"), "mine").expect("write");
    let FastForward::Stayed { reason, .. } = machines.follow() else {
        panic!("it has a change");
    };
    assert!(matches!(reason, Reason::HalfWritten { .. }), "{reason}");
    git(here, &["checkout", "-q", "first"]);
    assert_eq!(machines.follow(), FastForward::Advanced(2));
    assert_eq!(left_over(here), [] as [String; 0]);
    commit(here, "mine");
}
