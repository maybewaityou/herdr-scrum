//! Ending the programs that an agent has left, in a process of its own.

use std::collections::{BTreeMap, HashSet};
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::Signal;

use super::super::auto_review::tab::Alive;
use super::super::notify::{notification_title, notify};
use super::rules::is_named_like_this_program;
use super::{Group, Order, Program};
use crate::config::Config;
use crate::domain::{Board, EventKind, Message, event_note};
use crate::process_list::{self, Launch, Process, is_running, signal, with_descendants};
use crate::store::Store;

/// How long to wait for what.
struct Limits {
    /// Until the pane is closed. What closes it follows right away.
    pane_closes: Duration,
    /// Until what only works for the agent ends by itself, once that is gone.
    by_themselves: Duration,
    /// Until a program has ended that was asked to.
    tidy_up: Duration,
    /// Until the system has ended one.
    killed: Duration,
}

const LIMITS: Limits = Limits {
    pane_closes: Duration::from_secs(20),
    by_themselves: Duration::from_secs(1),
    tidy_up: Duration::from_secs(5),
    killed: Duration::from_secs(2),
};
const LOOK_AGAIN: Duration = Duration::from_millis(100);
/// How many process ids of one name the human gets to see.
const SHOWN: usize = 20;

/// What has become of the programs.
#[derive(Debug, Default)]
struct Outcome {
    ended: Vec<Program>,
    /// Not even the system could end these.
    stuck: Vec<Program>,
}

/// End what the `order` says, once the panes are closed. The history of the item `key` gets what
/// has become of it, and the human hears of what still runs.
pub fn end(store: &mut Store, config: &Config, board: &Board, key: &str, order: Order) {
    // The next one would count the same programs. Without the lock they are ended all the same.
    let item = store.get_item(board.id, key).ok().flatten();
    let _turn = item.map(|item| Alive::hold_in_turn(store, &format!("leftovers-{}", item.id)));
    let Order { groups, mut unsure } = order;
    // Otherwise the panes are still open, with all that runs in there.
    if let Some(outcome) = end_groups(groups, &LIMITS) {
        unsure.retain(|program| is_running(program.id));
        tell(store, config, board, key, outcome, unsure);
    }
}

fn tell(
    store: &mut Store,
    config: &Config,
    board: &Board,
    key: &str,
    outcome: Outcome,
    unsure: Vec<Program>,
) {
    let Outcome { ended, stuck } = outcome;
    let mut record = |kind, template, text: String| {
        let note = Message::new(template, [text]).to_string();
        // The item may have been deleted meanwhile.
        let _ = store.record_item_event(board.id, key, kind, Some(&note));
        note
    };
    if !ended.is_empty() {
        let kind = EventKind::LeftoversEnded;
        record(kind, event_note::LEFTOVERS_ENDED, counted(&ended));
    }
    let mut kept = Vec::new();
    for (template, programs) in [
        (event_note::LEFTOVERS_STUCK, stuck),
        (event_note::LEFTOVERS_UNSURE, unsure),
    ] {
        if !programs.is_empty() {
            let kind = EventKind::LeftoversKept;
            kept.push(record(kind, template, with_ids(&programs)));
        }
    }
    if config.notifications.enabled {
        let title = notification_title(Some(&board.slug));
        for note in kept {
            // The history of the item says so as well.
            let _ = notify(&config.notifications, &title, &format!("{key}: {note}"));
        }
    }
}

/// `None` if all of the panes stay open.
fn end_groups(mut groups: Vec<Group>, limits: &Limits) -> Option<Outcome> {
    let deadline = Instant::now() + limits.pane_closes;
    let mut outcome = groups.is_empty().then(Outcome::default);
    while !groups.is_empty() {
        let is_closed = |group: &mut Group| !group.shell.is_some_and(is_running);
        let closed: Vec<Group> = groups.extract_if(.., is_closed).collect();
        if !closed.is_empty() {
            let programs = closed.into_iter().flat_map(|group| group.programs);
            let outcome = outcome.get_or_insert_default();
            end_programs(programs.collect(), limits, outcome);
            continue;
        }
        if Instant::now() >= deadline {
            break;
        }
        // The agent may still be starting something.
        let all = process_list::list();
        for group in &mut groups {
            add_started(&mut group.programs, &all);
        }
        thread::sleep(LOOK_AGAIN);
    }
    outcome
}

fn end_programs(mut programs: Vec<Program>, limits: &Limits, outcome: &mut Outcome) {
    wait_for(&programs, limits.by_themselves);
    programs.retain(|program| is_running(program.id));
    // Once they have ended, nothing tells any more what they have started.
    add_started(&mut programs, &process_list::list());
    // One that is stopped only hears of the first signal once it goes on.
    send(&programs, &[Signal::TERM, Signal::CONT]);
    wait_for(&programs, limits.tidy_up);
    // One that sees to it that another one runs may just have started that again.
    add_started(&mut programs, &process_list::list());
    send(&programs, &[Signal::KILL]);
    wait_for(&programs, limits.killed);
    for program in programs {
        match is_running(program.id) {
            true => outcome.stuck.push(program),
            false => outcome.ended.push(program),
        }
    }
}

fn send(programs: &[Program], signals: &[Signal]) {
    for program in programs {
        for wanted in signals {
            signal(program.id, *wanted);
        }
    }
}

/// Wait until they have ended, but not longer than `limit`.
fn wait_for(programs: &[Program], limit: Duration) {
    let deadline = Instant::now() + limit;
    while programs.iter().any(|it| is_running(it.id)) && Instant::now() < deadline {
        thread::sleep(LOOK_AGAIN);
    }
}

/// Add what the `programs` that still run have started since, except for the board's own
/// processes and what those have started.
fn add_started(programs: &mut Vec<Program>, all: &[Process]) {
    let is_known = |process: &&Process| programs.iter().any(|it| it.id == process.id);
    let known: HashSet<u32> = all.iter().filter(is_known).map(Process::pid).collect();
    let started = with_descendants(known.clone(), all);
    let started: Vec<(&Process, Launch)> = all
        .iter()
        .filter(|it| started.contains(&it.pid()))
        .map(|it| (it, process_list::launch(it.pid()).unwrap_or_default()))
        .collect();
    // One above the programs says nothing about them.
    let own = started.iter();
    let own = own.filter(|(process, launch)| is_named_like_this_program(process, launch));
    let own = with_descendants(own.map(|(process, _)| process.pid()).collect(), all);
    for (process, launch) in started {
        if !known.contains(&process.pid()) && !own.contains(&process.pid()) {
            programs.push(Program {
                id: process.id,
                name: launch.name().unwrap_or_else(|| process.name.clone()),
            });
        }
    }
}

fn by_name(programs: &[Program]) -> BTreeMap<&str, Vec<u32>> {
    let mut names: BTreeMap<&str, Vec<u32>> = BTreeMap::new();
    for program in programs {
        names.entry(&program.name).or_default().push(program.id.pid);
    }
    names
}

/// How many there are of each name, such as `node (1), yes (32)`.
fn counted(programs: &[Program]) -> String {
    let names = by_name(programs).into_iter();
    let names = names.map(|(name, pids)| format!("{name} ({})", pids.len()));
    names.collect::<Vec<_>>().join(", ")
}

/// Each name with its process ids, such as `node (PID 812), yes (PID 901, 902)`.
fn with_ids(programs: &[Program]) -> String {
    let names = by_name(programs).into_iter().map(|(name, pids)| {
        let mut shown: Vec<String> = pids.iter().take(SHOWN).map(u32::to_string).collect();
        if pids.len() > SHOWN {
            shown.push("…".to_string());
        }
        format!("{name} (PID {})", shown.join(", "))
    });
    names.collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::process::{Child, Command, Stdio};

    use crate::config::NotificationsConfig;
    use crate::process;
    use crate::process_list::{ProcessId, read};
    use crate::service::moves::tests::new_item;

    const SHORT: Limits = Limits {
        pane_closes: Duration::from_millis(300),
        by_themselves: Duration::from_millis(100),
        tidy_up: Duration::from_millis(500),
        killed: Duration::from_secs(20),
    };
    const READY: Duration = Duration::from_secs(20);

    /// A process that uses no processor time, and ends with the test.
    struct Running(Child);

    impl Running {
        fn start(script: &str) -> Self {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", script]).stdin(Stdio::null());
            Self(process::spawn(&mut command).expect("start"))
        }

        fn sleep() -> Self {
            Self::start("exec sleep 60")
        }

        fn program(&self) -> Program {
            Program {
                id: read(self.0.id()).expect("it runs").id,
                name: "server".to_string(),
            }
        }

        /// The `sleep` that it has started, once that is one.
        fn child(&self) -> ProcessId {
            let deadline = Instant::now() + READY;
            loop {
                let all = process_list::list();
                let mut children = all.iter().filter(|it| it.parent == self.0.id());
                if let Some(child) = children.find(|it| it.name == "sleep") {
                    return child.id;
                }
                assert!(Instant::now() < deadline, "it has not started any");
                thread::sleep(Duration::from_millis(10));
            }
        }
    }

    impl Drop for Running {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn group(shell: Option<&Running>, programs: &[&Running]) -> Group {
        Group {
            shell: shell.map(|shell| shell.program().id),
            programs: programs.iter().map(|it| it.program()).collect(),
        }
    }

    fn program(name: &str, pid: u32) -> Program {
        Program {
            id: ProcessId { pid, began: 0 },
            name: name.to_string(),
        }
    }

    #[test]
    fn nothing_ends_as_long_as_the_pane_is_open() {
        let [shell, server, closed] = [(); 3].map(|()| Running::sleep());
        assert!(end_groups(vec![group(Some(&shell), &[&server])], &SHORT).is_none());
        assert!(is_running(server.program().id));

        // Another one has closed.
        let open = group(Some(&shell), &[&server]);
        let groups = vec![open, group(None, &[&closed])];
        let expected = [closed.program()];
        let outcome = end_groups(groups, &SHORT).expect("one is closed");
        assert_eq!(outcome.ended, expected);
        assert!(outcome.stuck.is_empty() && is_running(server.program().id));

        let groups = vec![group(Some(&shell), &[&server])];
        drop(shell);
        let outcome = end_groups(groups, &SHORT).expect("it is closed");
        assert_eq!(outcome.ended.len(), 1);
        assert!(end_groups(Vec::new(), &SHORT).is_some(), "it had none");
    }

    #[test]
    fn one_that_does_not_want_to_end_is_killed_with_all_that_it_has_started() {
        let stubborn = Running::start("trap '' TERM; sleep 60 & wait; sleep 60");
        let child = stubborn.child();
        let stopped = Running::sleep();
        assert!(signal(stopped.program().id, Signal::STOP));
        let groups = vec![group(None, &[&stubborn, &stopped])];
        let outcome = end_groups(groups, &SHORT).expect("it is closed");
        assert!(outcome.stuck.is_empty(), "{outcome:?}");
        // The child ignores the signal as well.
        assert_eq!(counted(&outcome.ended), "server (2), sleep (1)");
        assert!(!is_running(child) && read(stopped.0.id()).is_none());
    }

    #[test]
    fn what_a_process_of_the_board_has_started_is_only_left_out_below_the_programs() {
        // No system gives such numbers to a process.
        let process = |pid: u32, parent: u32, name: &str| Process {
            id: ProcessId { pid, began: 0 },
            began_at: jiff::Timestamp::UNIX_EPOCH,
            parent,
            session: pid,
            has_terminal: false,
            had_terminal: false,
            name: name.to_string(),
        };
        let [above, server, child, own, its_own] = [1, 2, 3, 4, 5].map(|it| 1_000_000_000 + it);
        let all = [
            process(above, 1, "herdr-scrum"),
            process(server, above, "server"),
            process(child, server, "node"),
            process(own, server, "herdr-scrum"),
            process(its_own, own, "cargo"),
        ];
        let mut programs = vec![program("server", server)];
        add_started(&mut programs, &all);
        assert_eq!(
            programs,
            [program("server", server), program("node", child)]
        );
    }

    #[test]
    fn a_number_that_another_process_has_by_now_is_left_alone() {
        let running = Running::sleep();
        let mut earlier = running.program();
        earlier.id.began -= 1;
        let programs = vec![earlier];
        let shell = None;
        let outcome = end_groups(vec![Group { shell, programs }], &SHORT).expect("closed");
        assert!(outcome.ended.is_empty() && outcome.stuck.is_empty());
        assert!(is_running(running.program().id));
    }

    #[test]
    fn the_human_hears_of_what_still_runs() {
        let dir = tempfile::tempdir().expect("dir");
        let told = dir.path().join("told");
        let notifier = dir.path().join("notifier");
        let script = format!("#!/bin/sh\necho \"$2\" >> '{}'\n", told.display());
        crate::test_script::write_script(&notifier, script);
        let config = Config {
            notifications: NotificationsConfig {
                enabled: true,
                command: Some(notifier.to_string_lossy().into_owned()),
            },
            ..Config::default()
        };
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", None).unwrap();
        let item = store.create_item(board.id, &new_item("work"), None);
        let item = item.expect("item");
        let mut tell = |ended: &[Program], stuck: &[Program], unsure: &[Program]| {
            let (ended, stuck) = (ended.to_vec(), stuck.to_vec());
            let outcome = Outcome { ended, stuck };
            tell(
                &mut store,
                &config,
                &board,
                &item.key,
                outcome,
                unsure.to_vec(),
            );
            let events = store.events_for_item(item.id).expect("events");
            let events = events.iter().skip(1);
            let events = events.map(|it| format!("{}: {}", it.kind, it.note.clone().unwrap()));
            events.collect::<Vec<_>>()
        };

        assert!(tell(&[], &[], &[]).is_empty());
        let [node, yes, more] = [("node", 8), ("yes", 9), ("yes", 10)].map(|(n, p)| program(n, p));
        let events = tell(
            &[yes.clone(), node.clone(), more.clone()],
            std::slice::from_ref(&node),
            &[yes, more],
        );
        let stuck = "an agent has left programs running that cannot be ended: node (PID 8)";
        let unsure = "still running, because it is not certain that an agent of the item has \
                      started them: yes (PID 9, 10)";
        assert_eq!(
            events,
            [
                "leftovers_ended: ended what an agent had left running: node (1), yes (2)",
                &format!("leftovers_kept: {stuck}"),
                &format!("leftovers_kept: {unsure}"),
            ]
        );
        let told = std::fs::read_to_string(told).expect("notifications");
        assert_eq!(told, format!("S-1: {stuck}\nS-1: {unsure}\n"));
    }

    #[test]
    fn of_many_programs_the_human_sees_the_first_ids() {
        let many: Vec<Program> = (1..=32).map(|pid| program("yes", pid)).collect();
        assert_eq!(counted(&many), "yes (32)");
        let text = with_ids(&many);
        assert!(text.starts_with("yes (PID 1, 2, 3, "), "{text}");
        assert!(text.ends_with(", 19, 20, …)"), "{text}");
    }
}
