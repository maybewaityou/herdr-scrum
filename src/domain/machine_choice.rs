//! Which Machine the Start Queue chooses for an item that no human has given to one.
//!
//! It goes through the queue in its order. So every process that asks at the same moment gets
//! the same answer, and what the human is shown is what would happen.

use std::collections::{HashMap, HashSet};

use serde::Serialize;

use super::{Difficulty, QueuedStart};

/// What the settings say about a Machine that gets new items.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineRule {
    pub name: String,
    /// Those with a lower one are chosen first.
    pub rank: i64,
    /// How many items may be In Progress there; `None` for any number.
    pub limit: Option<u32>,
    /// How hard the hardest items are that it takes; `None` if it takes all.
    pub max_difficulty: Option<Difficulty>,
}

/// What the queue has to know to choose, and the database does not.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MachineRules {
    /// This computer may be one of them.
    pub machines: Vec<MachineRule>,
    /// The sockets of the Herdr sessions of this computer that cannot be reached. Nobody can
    /// start here what was queued there.
    pub unreachable: HashSet<String>,
    /// The entries of the queue whose turn it has been here for minutes, without a look from
    /// their Herdr session.
    pub overdue: HashSet<i64>,
    /// The names of the Machines that are online again, but perhaps only for a moment, see
    /// [`Absence`](super::Absence).
    pub unsettled: HashSet<String>,
    /// How hard the hardest items are that this computer takes; `None` if it takes all. The queue
    /// chooses a Machine for harder ones that have none, whatever they were queued for.
    pub max_difficulty_here: Option<Difficulty>,
}

impl MachineRules {
    fn can_start_here(&self, queued: &QueuedStart) -> bool {
        !self.unreachable.contains(&queued.herdr_socket) && !self.overdue.contains(&queued.id)
    }
}

/// A Machine that the queue can choose: it gets new items and has joined the board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub rule: MachineRule,
    pub is_here: bool,
    pub is_online: bool,
    /// How many items of the board are In Progress there or about to be.
    pub at_work: u32,
}

impl Candidate {
    fn has_room(&self) -> bool {
        self.is_online && self.rule.limit.is_none_or(|limit| self.at_work < limit)
    }

    /// The smallest one is chosen. The items are spread over Machines with the same rank, and
    /// this computer comes first if nothing else makes a difference.
    fn order(&self) -> (i64, u32, bool, &str) {
        let Self { rule, at_work, .. } = self;
        (rule.rank, *at_work, !self.is_here, &rule.name)
    }
}

/// The Machine of an item in the Start Queue that is up to the queue. It decides when the item
/// is dispatched or started, and not before.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct QueueChoice {
    /// The one that it would choose now, whether or not the item still waits for others.
    pub now: Option<String>,
    /// Why it cannot choose any. `None` as well if nobody knows here, as on the copy of a
    /// board: that depends on the settings of its Main Machine.
    pub waits_for: Option<Lack>,
    /// How hard the item is. Only a Machine that takes such items is chosen.
    #[serde(skip)]
    pub difficulty: Difficulty,
}

/// What no Machine has that the queue could choose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Lack {
    /// Some are online, and all of them are full.
    Room,
    Online,
    /// There is none: those that have joined the board get no new items, or none that are so
    /// hard.
    Machine,
}

impl Lack {
    /// The word of the protocol and of the copies.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Room => "room",
            Self::Online => "online",
            Self::Machine => "machine",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "room" => Some(Self::Room),
            "online" => Some(Self::Online),
            "machine" => Some(Self::Machine),
            _ => None,
        }
    }
}

/// Find out what the queue would choose now for each of the items that this is up to.
///
/// Whoever is before another one gets the last place, also if it is assigned to the Machine.
/// Items that wait for others take none.
pub fn choose(
    queue: &mut [(String, QueuedStart)],
    machines: &mut [Candidate],
    rules: &MachineRules,
) {
    for (_, queued) in queue {
        let can_start_here = rules.can_start_here(queued);
        let waits = !queued.is_starting() && !queued.has_open_dependencies();
        let Some(choice) = &mut queued.choice else {
            let destination = queued.destination.as_ref();
            let there = machines.iter_mut().find(|it| match destination {
                Some(destination) => destination.machine == it.rule.name,
                None => it.is_here && can_start_here,
            });
            if let Some(there) = there.filter(|there| waits && there.has_room()) {
                there.at_work += 1;
            }
            continue;
        };
        if queued.starting_since.is_some() {
            // One that is dispatched leaves the queue instead.
            let here = machines.iter().find(|machine| machine.is_here);
            choice.now = here.map(|here| here.rule.name.clone());
            continue;
        }
        let difficulty = choice.difficulty;
        let takes_it = |it: &Candidate| difficulty.is_within(it.rule.max_difficulty);
        let is_possible =
            |it: &Candidate| takes_it(it) && it.is_online && (can_start_here || !it.is_here);
        let free = machines
            .iter_mut()
            .filter(|it| is_possible(it) && it.has_room());
        *choice = match free.min_by(|one, other| one.order().cmp(&other.order())) {
            Some(best) => {
                best.at_work += u32::from(waits);
                QueueChoice {
                    now: Some(best.rule.name.clone()),
                    waits_for: None,
                    difficulty,
                }
            }
            None => QueueChoice {
                now: None,
                waits_for: Some(if !machines.iter().any(takes_it) {
                    Lack::Machine
                } else if machines.iter().any(is_possible) {
                    Lack::Room
                } else {
                    Lack::Online
                }),
                difficulty,
            },
        };
    }
}

/// Count how many items are before each one that wait for nothing but room either. For one that
/// has a Machine, these are the others there, and those that may still be sent there. For one
/// that the queue chooses for, only others of that kind count: nobody knows whether the rest is
/// in its way. `here` is the name of this computer.
pub fn count_ahead(queue: &mut [(String, QueuedStart)], here: Option<&str>) {
    let mut there: HashMap<Option<String>, u32> = HashMap::new();
    let mut anywhere = 0;
    for (_, queued) in queue {
        let Some(choice) = &queued.choice else {
            let there = there
                .entry(queued.machine().map(str::to_string))
                .or_default();
            queued.ahead = *there + anywhere;
            // One that waits for its work gets the next room as well.
            *there += u32::from(queued.waits_for_room() || queued.awaits_work());
            continue;
        };
        queued.ahead = anywhere;
        if queued.is_starting() || queued.has_open_dependencies() {
            continue;
        }
        match &choice.now {
            Some(name) => {
                let machine = (here != Some(name)).then(|| name.clone());
                *there.entry(machine).or_default() += 1;
            }
            // One that waits for its work gets the next room as well.
            None => anywhere += u32::from(queued.waits_for_room() || queued.awaits_work()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::{Destination, StartState};

    fn machine(name: &str, rank: i64, limit: u32, at_work: u32) -> Candidate {
        Candidate {
            rule: MachineRule {
                name: name.to_string(),
                rank,
                limit: Some(limit),
                max_difficulty: None,
            },
            is_here: name == "mac",
            is_online: true,
            at_work,
        }
    }

    /// The items of a queue: `?` if it chooses their Machine, `mac` for this computer, or the
    /// name of another one. With a `~`, the item waits for another one.
    fn queue(items: &[&str]) -> Vec<(String, QueuedStart)> {
        let queued = items.iter().zip(1..).map(|(item, id)| {
            let name = item.trim_end_matches('~');
            let other = !["?", "mac"].contains(&name);
            let queued = QueuedStart {
                id,
                item_id: id,
                state: StartState::Queued,
                agent: "claude".to_string(),
                agent_args: None,
                herdr_socket: String::new(),
                queued_at: String::new(),
                starting_since: None,
                due_at: None,
                waits_for: item
                    .ends_with('~')
                    .then(|| "S-9".to_string())
                    .into_iter()
                    .collect(),
                waits_for_merge: Vec::new(),
                ahead: 0,
                destination: other.then(|| Destination {
                    machine: name.to_string(),
                    waits_until_online: false,
                    is_away: false,
                }),
                choice: (name == "?").then(QueueChoice::default),
                awaits_work_from: None,
            };
            (format!("S-{id}"), queued)
        });
        queued.collect()
    }

    /// What the queue chooses for those that this is up to: a name, or what is missing. Nobody
    /// starts the `overdue` ones here.
    fn choices(items: &[&str], machines: &[Candidate], overdue: &[i64]) -> Vec<String> {
        let mut queue = queue(items);
        let rules = MachineRules {
            overdue: overdue.iter().copied().collect(),
            ..MachineRules::default()
        };
        choose(&mut queue, &mut machines.to_vec(), &rules);
        let choices = queue.into_iter().filter_map(|(_, queued)| queued.choice);
        choices
            .map(|choice| match (choice.now, choice.waits_for) {
                (Some(name), None) => name,
                (None, Some(lack)) => format!("{lack:?}"),
                other => panic!("{other:?}"),
            })
            .collect()
    }

    #[test]
    fn the_first_in_rank_is_filled_before_the_next_one() {
        let machines = [
            machine("air", 1, 2, 0),
            machine("mac", 3, 1, 0),
            machine("mini", 2, 1, 0),
        ];
        assert_eq!(
            choices(&["?"; 6], &machines, &[]),
            ["air", "air", "mini", "mac", "Room", "Room"]
        );
    }

    #[test]
    fn machines_with_the_same_rank_get_equal_shares() {
        let machines = [
            machine("air", 3, 9, 1),
            machine("mac", 3, 9, 1),
            machine("mini", 3, 9, 0),
        ];
        // This computer first, then by name.
        assert_eq!(
            choices(&["?"; 5], &machines, &[]),
            ["mini", "mac", "air", "mini", "mac"]
        );
    }

    #[test]
    fn one_that_is_offline_or_full_is_passed_over() {
        let mut machines = [machine("air", 1, 9, 0), machine("mini", 5, 1, 0)];
        machines[0].is_online = false;
        assert_eq!(choices(&["?", "?"], &machines, &[]), ["mini", "Room"]);
        machines[1].is_online = false;
        assert_eq!(choices(&["?"], &machines, &[]), ["Online"]);
        assert_eq!(choices(&["?"], &[], &[]), ["Machine"]);
    }

    #[test]
    fn this_computer_is_passed_over_while_its_herdr_cannot_be_reached() {
        let both = [machine("air", 5, 1, 0), machine("mac", 1, 1, 0)];
        assert_eq!(choices(&["?", "?"], &both, &[1]), ["air", "mac"]);
        assert_eq!(choices(&["?"], &both[1..], &[1]), ["Online"]);
        // One that has to start here takes no place either then.
        assert_eq!(choices(&["mac", "?"], &both, &[]), ["air"]);
        assert_eq!(choices(&["mac", "?"], &both, &[1]), ["mac"]);

        let mut queue = queue(&["?"]);
        queue[0].1.herdr_socket = "/tmp/closed.sock".to_string();
        let rules = MachineRules {
            unreachable: HashSet::from(["/tmp/closed.sock".to_string()]),
            ..MachineRules::default()
        };
        choose(&mut queue, &mut both.to_vec(), &rules);
        assert_eq!(queue[0].1.next_machine(), Some("air"));
    }

    /// The first one in rank takes easy items only, and `mini` hard ones as well.
    #[test]
    fn an_item_only_goes_to_a_machine_that_takes_its_difficulty() {
        use Difficulty::{Easy, Hard, Medium};
        let limits = [Some(Easy), Some(Medium), None];
        let mut machines = [
            machine("air", 1, 9, 0),
            machine("mac", 2, 9, 0),
            machine("mini", 3, 1, 0),
        ];
        for (machine, limit) in machines.iter_mut().zip(limits) {
            machine.rule.max_difficulty = limit;
        }
        let choices = |items: &[Difficulty], machines: &[Candidate]| {
            let mut queue = queue(&vec!["?"; items.len()]);
            for ((_, queued), difficulty) in queue.iter_mut().zip(items) {
                queued.choice.as_mut().expect("a choice").difficulty = *difficulty;
            }
            choose(&mut queue, &mut machines.to_vec(), &MachineRules::default());
            let choices = queue.into_iter().filter_map(|(_, queued)| queued.choice);
            choices
                .map(|choice| (choice.now.unwrap_or_default(), choice.waits_for))
                .collect::<Vec<_>>()
        };
        let goes_to = |name: &str| (name.to_string(), None);
        let waits_for = |lack| (String::new(), Some(lack));
        assert_eq!(
            choices(&[Hard, Medium, Easy, Hard], &machines),
            [
                goes_to("mini"),
                goes_to("mac"),
                goes_to("air"),
                // The others have room, but not for this one.
                waits_for(Lack::Room)
            ]
        );
        machines[2].is_online = false;
        assert_eq!(choices(&[Hard], &machines), [waits_for(Lack::Online)]);
        assert_eq!(
            choices(&[Hard, Medium], &machines[..2]),
            [waits_for(Lack::Machine), goes_to("mac")]
        );
    }

    #[test]
    fn whoever_is_first_in_the_queue_gets_the_place() {
        let machines = [machine("air", 1, 1, 0), machine("mac", 3, 1, 0)];
        assert_eq!(choices(&["air", "?", "?"], &machines, &[]), ["mac", "Room"]);
        assert_eq!(choices(&["?", "air", "?"], &machines, &[]), ["air", "mac"]);
        // Its own Machine is full, which is nothing to the one behind it.
        assert_eq!(choices(&["air", "air", "?"], &machines, &[]), ["mac"]);
        // One that waits for others learns what there would be, and leaves it to the next one.
        assert_eq!(
            choices(&["?~", "air~", "?", "?~"], &machines, &[]),
            ["air", "air", "mac"]
        );
    }

    /// One that waits for its work before it starts keeps the next place, also when it has a
    /// Machine or none.
    #[test]
    fn one_that_waits_for_its_work_keeps_the_next_place() {
        for items in [["mac", "mac"], ["air", "air"]] {
            let mut queue = queue(&items);
            queue[0].1.awaits_work_from = Some("mini".to_string());
            count_ahead(&mut queue, Some("mac"));
            assert_eq!(queue[0].1.ahead, 0, "{items:?}");
            assert_eq!(queue[1].1.ahead, 1, "{items:?}");
        }
    }

    #[test]
    fn those_ahead_wait_for_the_same_place() {
        let ahead = |items: &[&str], machines: &[Candidate]| {
            let mut queue = queue(items);
            choose(&mut queue, &mut machines.to_vec(), &MachineRules::default());
            count_ahead(&mut queue, Some("mac"));
            let ahead = queue.into_iter().map(|(_, queued)| queued.ahead);
            ahead.collect::<Vec<_>>()
        };
        let full = [machine("air", 1, 1, 1), machine("mac", 3, 1, 1)];
        assert_eq!(
            ahead(&["?", "air", "?~", "?", "mac", "air"], &full),
            [0, 1, 1, 1, 2, 3]
        );
        // It is as good as gone to `air`.
        let free = [machine("air", 1, 1, 0), machine("mac", 3, 1, 1)];
        assert_eq!(ahead(&["?", "air", "?", "mac"], &free), [0, 1, 0, 1]);
    }
}
