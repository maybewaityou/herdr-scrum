//! Which programs an agent has started, as far as that is certain.
//!
//! The human works in the same places: they open terminals, editors and servers in the worktree
//! of an item. So where a program works never says enough about whose it is. These do:
//!
//! - It comes from the shell of the agent's pane, or from another program that does.
//! - It has the id of that pane in its environment, and nobody but the agent's programs above it.
//! - It has started one of these, or was started by one, or is in the same session of processes.
//!
//! macOS does not show the environment of its own programs, such as `sleep` and `yes`. One that
//! has lost its parent and is alone in its session could be the human's, wherever it works.
//!
//! Whatever else may be the agent's is left alone, and the human hears of it. That includes
//! programs that others may use by now, whoever has started them, see [`may_serve_others`].

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use jiff::Timestamp;

use crate::herdr::AGENT_KINDS;
use crate::process_list::{Launch, Process, is_orphan, with_ancestors, with_descendants};

/// The name of this program, whose processes are the board's own.
const OWN_NAME: &str = "herdr-scrum";

/// Programs that go on in the background and work for whoever asks them.
const SERVICES: [&str; 18] = [
    "SCREEN",
    "adb",
    "colima",
    "containerd",
    "docker",
    "dockerd",
    "git",
    "gpg-agent",
    "herdr",
    "limactl",
    "podman",
    "screen",
    "ssh",
    "ssh-agent",
    "sshd",
    "tmux",
    "watchman",
    "zellij",
];

/// A process, and what the system tells about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Seen {
    pub process: Process,
    pub launch: Launch,
    /// Where it works, for one that has lost its parent.
    pub directory: Option<PathBuf>,
}

impl Seen {
    pub fn name(&self) -> String {
        let name = self.launch.name();
        name.unwrap_or_else(|| self.process.name.clone())
    }

    fn pid(&self) -> u32 {
        self.process.pid()
    }

    /// Whether it is an agent of any kind. Some of them are run by an interpreter.
    fn is_an_agent(&self) -> bool {
        let is_kind = |name: &str| AGENT_KINDS.contains(&name);
        let script = self.launch.arguments.get(1).map(Path::new);
        let script = script.and_then(Path::file_name).unwrap_or_default();
        is_kind(&self.name()) || is_kind(&script.to_string_lossy())
    }
}

/// A pane that an agent of the item was in, and that is closed or about to be.
#[derive(Debug, Clone)]
pub(super) struct Pane {
    /// Herdr gives it another one if it moves to another workspace.
    pub ids: Vec<String>,
    /// What runs in it, as long as it is open.
    pub shell: Option<Process>,
    /// When it was closed at the latest, because somebody else has a pane with its id by now.
    pub closed_by: Option<Timestamp>,
    /// What was started in there earlier is the human's.
    pub since: Option<Timestamp>,
}

/// Whose programs to look for.
#[derive(Debug, Clone)]
pub(super) struct Case {
    pub panes: Vec<Pane>,
    /// The socket of the Herdr session of these panes, in all ways to write it.
    pub sockets: Vec<String>,
    /// The checkout that was made for the item.
    pub place: Option<PathBuf>,
    /// Whether no agent of the item goes on, so that nobody needs what runs in there.
    pub is_over: bool,
    /// All checkouts that the agents of the item may work in.
    pub checkouts: Vec<PathBuf>,
    /// When the first of the agents has begun.
    pub since: Timestamp,
    /// The process that asks, and the program that it runs.
    pub own_pid: u32,
    pub own_program: Option<PathBuf>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Judged {
    /// The agent's programs, for each of the panes.
    pub certain: Vec<HashSet<u32>>,
    /// They may be the agent's.
    pub unsure: HashSet<u32>,
}

pub(super) fn judge(all: &[Seen], case: &Case) -> Judged {
    let processes: Vec<Process> = all.iter().map(|seen| seen.process.clone()).collect();
    let by_pid: HashMap<u32, &Seen> = all.iter().map(|seen| (seen.pid(), seen)).collect();
    let pids = |is: &dyn Fn(&Seen) -> bool| -> HashSet<u32> {
        { all.iter() }.filter(|it| is(it)).map(Seen::pid).collect()
    };
    let orphans = pids(&|seen| is_orphan(&seen.process, &processes));

    // Whatever the reason would be.
    let shells = case.panes.iter().filter_map(|pane| pane.shell.as_ref());
    // The shells, which Herdr ends itself, and Herdr.
    let above: HashSet<u32> = shells
        .flat_map(|shell| with_ancestors(shell.pid(), &processes))
        .collect();
    let mut never = with_ancestors(case.own_pid, &processes);
    never.extend(&above);
    // Not what one of them has started above the panes, such as Herdr itself: the agents are
    // among that.
    let own = pids(&|seen| case.is_own(seen) && !above.contains(&seen.pid()));
    never.extend(with_descendants(own, &processes));
    // Not those that the panes run in: all that the agents have started comes from them.
    let services = pids(&|seen| {
        let pid = seen.pid();
        orphans.contains(&pid) && !above.contains(&pid) && may_serve_others(seen, case)
    });
    let services = with_descendants(services, &processes);

    let untouched: HashSet<u32> = never.union(&services).copied().collect();

    let mut judged = Judged::default();
    for pane in &case.panes {
        let mut certain = match &pane.shell {
            Some(shell) => pids(&|seen| seen.process.parent == shell.pid()),
            None => HashSet::new(),
        };
        for seen in all.iter().filter(|seen| case.is_from(seen, pane)) {
            let line = with_unknown_ancestors(seen, &by_pid);
            let began_at = line.iter().map(|pid| by_pid[pid].process.began_at).min();
            let from_open = { pane.shell.as_ref() }.is_some_and(|it| began_at >= Some(it.began_at));
            let from_closed = began_at >= Some(case.since) && case.is_from_closed(seen, pane);
            let has_only_these = line.last().is_some_and(|top| orphans.contains(top));
            let is_free = !line.iter().any(|pid| untouched.contains(pid));
            if has_only_these && is_free && (from_open || from_closed) {
                certain.extend(line);
            } else if has_only_these && (from_open || began_at >= Some(case.since)) {
                judged.unsure.insert(seen.pid());
            }
        }
        let shell = pane.shell.as_ref().map(Process::pid);
        let certain = with_their_sessions(certain, shell, &processes);
        let (certain, earlier) = certain.into_iter().partition(|pid| {
            let began_at = by_pid.get(pid).map(|seen| seen.process.began_at);
            pane.since.is_none_or(|since| began_at >= Some(since))
        });
        judged.certain.push(certain);
        judged.unsure.extend(earlier);
    }
    if case.is_over {
        let may_be_theirs = |seen: &Seen| {
            orphans.contains(&seen.pid())
                && !seen.process.has_terminal
                && seen.process.began_at >= case.since
                && case.is_in_place(seen)
        };
        judged.unsure.extend(pids(&may_be_theirs));
    }

    let mut known = HashSet::new();
    for certain in &mut judged.certain {
        // The agent may have started one of these as well.
        certain.retain(|pid| !untouched.contains(pid) && known.insert(*pid));
    }
    judged
        .unsure
        .retain(|pid| !never.contains(pid) && !known.contains(pid));
    judged
}

/// A process and those above it whose environment the system keeps to itself. They have the same
/// one, or it would not have got it from them.
fn with_unknown_ancestors(seen: &Seen, by_pid: &HashMap<u32, &Seen>) -> Vec<u32> {
    let mut line = vec![seen.pid()];
    let mut parent = by_pid.get(&seen.process.parent);
    while let Some(above) = parent.filter(|it| it.launch.environment.is_none()) {
        if line.contains(&above.pid()) {
            break;
        }
        line.push(above.pid());
        parent = by_pid.get(&above.process.parent);
    }
    line
}

/// These processes, all that they have started, and what shares a session with one of them. The
/// one of the pane's `shell` is left out: Herdr ends that. So is any other whose first process
/// still runs and is not among them.
fn with_their_sessions(pids: HashSet<u32>, shell: Option<u32>, all: &[Process]) -> HashSet<u32> {
    let mut found = with_descendants(pids, all);
    loop {
        let sessions: HashSet<u32> = all
            .iter()
            .filter(|it| found.contains(&it.pid()))
            .map(|it| it.session)
            .filter(|first| *first > 1 && Some(*first) != shell)
            .filter(|first| found.contains(first) || !all.iter().any(|it| it.pid() == *first))
            .collect();
        let before = found.len();
        let theirs = all.iter().filter(|it| sessions.contains(&it.session));
        found.extend(theirs.map(Process::pid));
        found = with_descendants(found, all);
        if found.len() == before {
            return found;
        }
    }
}

impl Case {
    /// Whether it is a process of the board, and not one that an agent has built for a try.
    fn is_own(&self, seen: &Seen) -> bool {
        let program = seen.launch.program.as_path();
        let is_built = { self.place.as_deref() }.is_some_and(|it| is_in(Some(program), it));
        is_named_like_this_program(&seen.process, &seen.launch)
            && (!is_built || self.own_program.as_deref() == Some(program))
    }

    /// Whether it was started in this pane of this Herdr session, by what its environment says.
    fn is_from(&self, seen: &Seen, pane: &Pane) -> bool {
        let id = seen.launch.variable("HERDR_PANE_ID");
        let socket = seen.launch.variable("HERDR_SOCKET_PATH");
        id.is_some_and(|id| pane.ids.iter().any(|it| it == id))
            && socket.is_some_and(|socket| self.sockets.iter().any(|it| it == socket))
    }

    /// Whether the agent has started it, for one that has the id of a pane that is closed. Herdr
    /// may have used the id for others before and after that, so the rest has to fit as well.
    fn is_from_closed(&self, seen: &Seen, pane: &Pane) -> bool {
        let process = &seen.process;
        let closed_by = match &pane.shell {
            // The session has begun anew since, with other processes in the same panes.
            Some(shell) => Some(shell.began_at),
            None => pane.closed_by,
        };
        !process.has_terminal
            && !process.had_terminal
            && closed_by.is_none_or(|closed_by| process.began_at < closed_by)
            && self.is_in_place(seen)
    }

    fn is_in_place(&self, seen: &Seen) -> bool {
        let place = self.place.as_deref();
        place.is_some_and(|place| is_in(seen.directory.as_deref(), place))
    }
}

pub(super) fn is_named_like_this_program(process: &Process, launch: &Launch) -> bool {
    let file = launch.program.file_name();
    process.name == OWN_NAME || file.is_some_and(|name| name == OWN_NAME)
}

/// Whether others may count on a program that has lost its parent, even though an agent was the
/// first to need it: the background process of Docker or of `codex`, or that of a build tool.
fn may_serve_others(seen: &Seen, case: &Case) -> bool {
    let process = &seen.process;
    let name = seen.name();
    let is_service = |name: &str| SERVICES.contains(&name);
    let directory = seen.directory.as_deref();
    let works_there = |it: &PathBuf| is_in(directory, it);
    // On macOS, the system has started it.
    process.session <= 1
        || is_service(&name)
        || is_service(&process.name)
        // It has left the agent on purpose, and does not work on the code of the item.
        || (process.leads_its_session()
            && (seen.is_an_agent() || !case.checkouts.iter().any(works_there)))
}

/// Whether this is in `place`. Both are real paths, without links.
fn is_in(path: Option<&Path>, place: &Path) -> bool {
    path.is_some_and(|path| path.starts_with(place))
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::process_list::ProcessId;

    const HERE: &str = "/run/herdr.sock";
    const REPO: &str = "/work/demo";
    const PLACE: &str = "/work/worktrees/s-1";
    /// Herdr, the shell of the agent's pane, the agent, and the command that is asked for this.
    const HERDR: u32 = 20;
    const SHELL: u32 = 100;
    const AGENT: u32 = 101;
    const OWN: u32 = 900;

    fn at(second: i64) -> Timestamp {
        Timestamp::from_second(1_800_000_000 + second).expect("a time")
    }

    /// A process that began `pid` seconds after the others, and works in the item's worktree.
    fn process(pid: u32, parent: u32, name: &str) -> Seen {
        Seen {
            process: Process {
                id: ProcessId { pid, began: 0 },
                began_at: at(pid.into()),
                parent,
                session: pid,
                has_terminal: false,
                had_terminal: false,
                name: name.to_string(),
            },
            launch: Launch {
                program: Path::new("/opt/bin").join(name),
                arguments: vec![name.to_string()],
                environment: Some(vec!["PATH=/bin".to_string()]),
            },
            directory: Some(Path::new(PLACE).join("src")),
        }
    }

    impl Seen {
        fn in_pane(self, id: &str) -> Self {
            self.in_pane_of(id, HERE)
        }

        fn in_pane_of(mut self, id: &str, socket: &str) -> Self {
            self.launch.environment = Some(vec![
                format!("HERDR_PANE_ID={id}"),
                format!("HERDR_SOCKET_PATH={socket}"),
            ]);
            self
        }

        /// The system does not show its environment.
        fn hidden(mut self) -> Self {
            self.launch.environment = None;
            self
        }

        /// Its first process has ended, unless there is one with this id.
        fn in_session(mut self, session: u32) -> Self {
            self.process.session = session;
            self
        }

        fn at(mut self, directory: &str) -> Self {
            self.directory = Some(directory.into());
            self
        }

        fn in_terminal(mut self) -> Self {
            self.process.has_terminal = true;
            self
        }

        fn had_terminal(mut self) -> Self {
            self.process.had_terminal = true;
            self
        }

        fn began(mut self, second: i64) -> Self {
            self.process.began_at = at(second);
            self
        }
    }

    /// What always runs: Herdr with the pane of the agent, and the command that is asked.
    fn with(others: impl IntoIterator<Item = Seen>) -> Vec<Seen> {
        let mut all = vec![
            process(HERDR, 1, "herdr").at("/"),
            process(SHELL, HERDR, "zsh").in_terminal(),
            process(AGENT, SHELL, "claude")
                .in_session(SHELL)
                .in_terminal()
                .in_pane("w1:p1"),
            process(OWN, 1, OWN_NAME),
        ];
        all.extend(others);
        all
    }

    /// The item is over, and its agent is in the pane `w1:p1`.
    fn case() -> Case {
        let shell = process(SHELL, HERDR, "zsh").in_terminal().process;
        Case {
            panes: vec![Pane {
                ids: vec!["w1:p1".to_string()],
                shell: Some(shell),
                closed_by: None,
                since: None,
            }],
            sockets: vec![HERE.to_string()],
            place: Some(PLACE.into()),
            is_over: true,
            checkouts: vec![PLACE.into(), REPO.into()],
            since: at(AGENT.into()),
            own_pid: OWN,
            own_program: Some("/opt/bin/herdr-scrum".into()),
        }
    }

    fn closed() -> Case {
        let mut case = case();
        case.panes[0].shell = None;
        case
    }

    /// The ids of those that are ended, except for the agent, and of those that the human hears of.
    fn judged(all: &[Seen], case: &Case) -> (Vec<u32>, Vec<u32>) {
        let sorted = |pids: Vec<u32>| {
            let mut pids: Vec<u32> = pids.into_iter().filter(|pid| *pid != AGENT).collect();
            pids.sort_unstable();
            pids
        };
        let judged = judge(all, case);
        let ended = judged.certain.iter().flatten().copied().collect();
        (sorted(ended), sorted(judged.unsure.into_iter().collect()))
    }

    fn ended(all: &[Seen], case: &Case) -> Vec<u32> {
        let (ended, unsure) = judged(all, case);
        assert_eq!(unsure, [] as [u32; 0]);
        ended
    }

    fn unsure(all: &[Seen], case: &Case) -> Vec<u32> {
        let (ended, unsure) = judged(all, case);
        assert_eq!(ended, [] as [u32; 0]);
        unsure
    }

    #[test]
    fn all_that_comes_from_the_shell_of_the_pane_is_the_agents() {
        let all = with([
            process(110, AGENT, "node").hidden(),
            process(111, 110, "esbuild").hidden().at("/"),
            process(112, SHELL, "sleep").hidden().in_session(SHELL),
        ]);
        assert_eq!(ended(&all, &case()), [110, 111, 112]);
        assert!(judge(&all, &case()).certain[0].contains(&AGENT));
    }

    #[test]
    fn root_also_sees_the_process_that_all_others_come_from() {
        let mut first = process(1, 0, "systemd").at("/");
        first.process.began_at = at(0);
        let all = with([
            first,
            process(110, AGENT, "node"),
            process(111, 1, "server").in_pane("w1:p1").in_session(109),
        ]);
        assert_eq!(ended(&all, &case()), [110, 111]);
        assert_eq!(ended(&all, &closed()), [111]);
    }

    /// The checks of an item run its tests, and these can start a Herdr of their own.
    #[test]
    fn a_process_of_the_board_above_herdr_does_not_make_the_agents_programs_its_own() {
        let mut all = with([
            process(10, 1, OWN_NAME).at("/"),
            process(110, AGENT, "node"),
            process(111, 110, OWN_NAME).in_session(SHELL),
            process(112, 111, "cargo").in_session(SHELL),
        ]);
        all[0].process.parent = 10;
        assert_eq!(ended(&all, &case()), [110]);
    }

    #[test]
    fn an_orphan_has_the_id_of_the_pane_and_leads_to_others() {
        let all = with([
            process(110, 1, "node").in_pane("w1:p1").in_session(109),
            process(111, 110, "esbuild").hidden(),
            // The command that has started it and the first one has ended.
            process(112, 1, "yes").hidden().in_session(109).at("/"),
            process(113, 1, "server").in_pane("w1:p1").at(REPO),
        ]);
        let case = Case {
            place: None,
            ..case()
        };
        assert_eq!(ended(&all, &case), [110, 111, 112, 113]);
    }

    #[test]
    fn the_ids_of_another_session_of_herdr_are_somebody_elses() {
        let there = "/run/work/herdr.sock";
        let mut all = with([process(110, 1, "node").in_pane_of("w1:p1", there).at("/")]);
        assert_eq!(judged(&all, &case()), (vec![], vec![]));
        all[4].launch.environment = Some(vec!["HERDR_PANE_ID=w1:p1".to_string()]);
        assert_eq!(judged(&all, &case()), (vec![], vec![]));
    }

    #[test]
    fn a_pane_that_has_moved_has_both_ids() {
        let all = with([
            process(110, 1, "node").in_pane("w1:p1"),
            process(111, 1, "node").in_pane("w4:p2"),
        ]);
        let mut case = case();
        case.panes[0].ids.push("w4:p2".to_string());
        assert_eq!(ended(&all, &case), [110, 111]);
    }

    #[test]
    fn what_the_human_runs_in_the_same_worktree_is_left_alone() {
        let all = with([
            process(200, HERDR, "zsh").in_terminal(),
            process(201, 200, "vim").in_session(200).in_terminal(),
            process(202, 200, "vite").in_session(200).in_pane("w1:p2"),
            process(203, 1, "Code"),
            process(204, 203, "node"),
            process(210, 1, "zsh").in_terminal(),
            process(211, 210, "yes")
                .hidden()
                .in_session(210)
                .in_terminal(),
        ]);
        let (ended, unsure) = judged(&all, &case());
        assert_eq!(ended, [] as [u32; 0]);
        // It has no parent, so it could also be what an agent has started without its environment.
        assert_eq!(unsure, [203]);
    }

    /// The terminal that it was started in is closed by now.
    #[test]
    fn the_human_hears_of_what_may_be_theirs_or_the_agents() {
        let all = with([
            process(210, 1, "node").in_pane("w1:p2").in_session(209),
            process(211, 1, "yes")
                .hidden()
                .in_session(208)
                .had_terminal(),
            process(212, 1, "node").in_session(207),
        ]);
        assert_eq!(unsure(&all, &case()), [210, 211, 212]);
        // Nobody asks about those while the item goes on.
        let goes_on = Case {
            is_over: false,
            ..case()
        };
        assert_eq!(judged(&all, &goes_on), (vec![], vec![]));
    }

    /// The human can have started them there as well, from an editor or with a script.
    #[test]
    fn where_a_program_works_is_never_enough() {
        let sleep = || process(120, 1, "sleep").hidden().in_session(119);
        for case in [case(), closed()] {
            for doubtful in [sleep(), sleep().in_session(120), sleep().in_session(1)] {
                assert_eq!(unsure(&with([doubtful]), &case), [120]);
            }
            // It was there before the item, works elsewhere, or belongs to a terminal.
            for theirs in [
                sleep().began(i64::from(AGENT) - 1),
                sleep().at(REPO),
                sleep().at("/work/worktrees/s-10"),
                sleep().in_terminal(),
            ] {
                assert_eq!(judged(&with([theirs]), &case), (vec![], vec![]));
            }
        }
        let shared = Case {
            place: None,
            ..case()
        };
        assert_eq!(judged(&with([sleep().at(REPO)]), &shared), (vec![], vec![]));
    }

    #[test]
    fn a_program_that_keeps_its_environment_to_itself_has_that_of_what_it_starts() {
        let script = || process(120, 1, "bash").hidden();
        let all = with([
            script(),
            process(121, 120, "bash").hidden(),
            process(122, 121, "node").in_pane("w1:p1"),
            process(123, 120, "sleep").hidden(),
        ]);
        assert_eq!(ended(&all, &case()), [120, 121, 122, 123]);
        assert_eq!(ended(&all, &closed()), [120, 121, 122, 123]);
        // Something else is above it, or it was there before the pane.
        for doubtful in [process(120, 1, "bash"), script().began(1)] {
            let all = with([doubtful.at("/"), process(122, 120, "node").in_pane("w1:p1")]);
            assert_eq!(judged(&all, &case()), (vec![], vec![]));
        }
    }

    #[test]
    fn the_agents_and_the_checks_of_other_items_are_left_alone() {
        let place = "/work/worktrees/s-2";
        let all = with([
            process(300, HERDR, "zsh").in_terminal().at(place),
            process(301, 300, "claude").in_pane("w2:p1").at(place),
            process(302, 1, "node").in_pane("w2:p1").at(place),
            process(303, 1, "sleep").hidden().in_session(299).at(place),
            process(310, HERDR, "zsh").in_terminal().at(place),
            process(311, 310, OWN_NAME).in_pane("w2:p2").at(place),
            process(312, 311, "cargo").in_pane("w2:p2").at(place),
        ]);
        assert_eq!(judged(&all, &case()), (vec![], vec![]));
        assert_eq!(judged(&all, &closed()), (vec![], vec![]));
    }

    #[test]
    fn the_processes_of_the_board_are_left_alone_wherever_they_were_started() {
        let all = with([
            // The checks of the item, which its agent runs.
            process(110, AGENT, "zsh").hidden(),
            process(111, 110, OWN_NAME).in_pane("w1:p1").in_session(110),
            process(112, 111, "cargo").in_pane("w1:p1").in_session(110),
            // What a command of the board has started in the background.
            process(120, 1, OWN_NAME).in_pane("w1:p1"),
            process(121, 120, "git").in_pane("w1:p1"),
        ]);
        assert_eq!(ended(&all, &case()), [110]);
        assert_eq!(judged(&all, &closed()), (vec![], vec![]));
    }

    #[test]
    fn what_an_agent_has_built_for_a_try_is_not_the_board() {
        let mut built = process(110, 1, OWN_NAME).in_pane("w1:p1");
        built.launch.program = Path::new(PLACE).join("target/debug/herdr-scrum");
        let all = with([built.clone(), process(111, 110, "sleep").hidden()]);
        assert_eq!(ended(&all, &case()), [110, 111]);
        let itself = Case {
            own_program: Some(built.launch.program),
            ..case()
        };
        assert_eq!(judged(&all, &itself), (vec![], vec![]));
    }

    /// A Finalizer runs the command that ends the item, and Herdr then closes its pane.
    #[test]
    fn the_command_that_asks_is_left_alone_and_so_is_whoever_runs_it() {
        let all = [
            process(HERDR, 1, "herdr").in_pane("w1:p1").at("/"),
            process(SHELL, HERDR, "zsh").in_terminal(),
            process(AGENT, SHELL, "claude").in_pane("w1:p1"),
            process(110, AGENT, "zsh").in_pane("w1:p1"),
            process(OWN, 110, OWN_NAME).in_pane("w1:p1"),
            process(111, AGENT, "node").in_pane("w1:p1"),
            // Herdr was started from a pane like that, and so was what it starts.
            process(130, HERDR, "helper").in_pane("w1:p1"),
        ];
        let judged = judge(&all, &case());
        assert_eq!(judged.certain, [HashSet::from([111])]);
        assert_eq!(judged.unsure, HashSet::new());
    }

    #[test]
    fn a_program_that_others_may_use_goes_on() {
        let from_agent = |pid, name| process(pid, 1, name).in_pane("w1:p1");
        let all = with([
            from_agent(110, "com.docker.backend").in_session(1).at("/"),
            process(111, 110, "com.docker.build").in_session(1),
            from_agent(112, "codex"),
            from_agent(113, "tmux"),
            process(114, 113, "zsh").in_terminal(),
            from_agent(115, "java").at("/home/me/.gradle/daemon"),
            // In the background, but on the code of the item.
            from_agent(116, "server"),
            // Not in the background by itself.
            from_agent(117, "claude").in_session(109),
            process(118, AGENT, "ssh"),
        ]);
        let (ended, unsure) = judged(&all, &case());
        assert_eq!(ended, [116, 117, 118]);
        assert_eq!(unsure, [110, 112, 113, 115]);
    }

    #[test]
    fn after_the_pane_is_closed_the_rest_has_to_fit_as_well() {
        let node = || process(120, 1, "node").in_pane("w1:p1").in_session(119);
        assert_eq!(ended(&with([node()]), &closed()), [120]);
        for doubtful in [node().at(REPO), node().had_terminal()] {
            assert_eq!(unsure(&with([doubtful]), &closed()), [120]);
        }
        // Before the agent, the id was that of another pane.
        let earlier = node().began(i64::from(AGENT) - 1);
        assert_eq!(judged(&with([earlier]), &closed()), (vec![], vec![]));

        // And so it is by now.
        let mut case = closed();
        case.panes[0].closed_by = Some(at(130));
        assert_eq!(ended(&with([node()]), &case), [120]);
        assert_eq!(unsure(&with([node().began(131)]), &case), [120]);
    }

    /// The human has opened the terminal, and has linked the agent in it to the item later on.
    #[test]
    fn what_was_there_before_the_agent_is_the_humans() {
        let all = with([
            process(110, 1, "node").in_pane("w1:p1"),
            process(111, AGENT, "node").in_pane("w1:p1"),
            process(120, 111, "esbuild").in_pane("w1:p1"),
            process(121, 1, "node").in_pane("w1:p1"),
        ]);
        let mut case = case();
        case.panes[0].since = Some(at(115));
        assert_eq!(judged(&all, &case), (vec![120, 121], vec![110, 111]));
    }

    #[test]
    fn each_program_belongs_to_one_pane() {
        let all = with([
            process(110, AGENT, "node").in_pane("w1:p1"),
            process(200, HERDR, "zsh").in_terminal(),
            process(201, 200, "codex").in_pane("w1:p5").in_terminal(),
            process(202, 201, "sleep").hidden(),
            process(203, 1, "sleep").hidden().in_session(202),
        ]);
        let mut case = case();
        case.panes.push(Pane {
            ids: vec!["w1:p5".to_string()],
            shell: Some(all[5].process.clone()),
            closed_by: None,
            since: None,
        });
        let judged = judge(&all, &case);
        let certain = [HashSet::from([AGENT, 110]), HashSet::from([201, 202, 203])];
        assert_eq!(judged.certain, certain);
        assert_eq!(judged.unsure, HashSet::new());
    }
}
