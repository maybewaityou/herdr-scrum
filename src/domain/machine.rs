//! Machines, which items are assigned to: their names, and what the Hub says about them.

use std::collections::BTreeMap;

use jiff::{SignedDuration, Timestamp};
use unicode_width::UnicodeWidthStr;

use super::absence::{Absence, Away};
use super::item::DomainError;

const LONGEST: usize = 32;

/// How many display columns a Machine's alias may take.
pub const MAX_ALIAS_WIDTH: usize = 20;

/// A list of the Machines that is older says nothing any more about who is Offline. The
/// Hub takes a Machine for that after the same time.
const LIST_IS_OLD: SignedDuration = SignedDuration::from_secs(150);

/// A list with nothing new in it is recorded no more often than this.
const LIST_IS_RECENT: SignedDuration = SignedDuration::from_secs(30);

/// A Machine that is online may be without a Live Connection for this long before the human
/// hears of it. An update of the plugin interrupts it for some seconds.
const SHORT_BREAK: SignedDuration = SignedDuration::from_mins(2);

/// How a Machine is shown to the human: its alias if it has one, otherwise its name.
pub fn machine_display_name<'a>(name: &'a str, alias: Option<&'a str>) -> &'a str {
    alias.unwrap_or(name)
}

/// What is wrong with the alias of a Machine.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AliasProblem {
    #[error("alias must not be empty")]
    Empty,
    #[error("alias must not contain control characters")]
    ControlCharacters,
    #[error("alias must be at most {MAX_ALIAS_WIDTH} columns wide, not {0}")]
    TooWide(usize),
    #[error("alias \"{alias}\" is already the alias of {other}")]
    Taken { alias: String, other: String },
    #[error("alias must not be the name of another machine: {0}")]
    NameOfAnother(String),
}

/// The alias of a Machine as somebody wrote it, trimmed, or what is wrong with it.
/// [`guard_own_alias`] says whether it belongs to this Machine alone.
pub fn machine_alias(text: &str) -> Result<String, AliasProblem> {
    let alias = text.trim();
    if alias.is_empty() {
        return Err(AliasProblem::Empty);
    }
    if alias.chars().any(char::is_control) {
        return Err(AliasProblem::ControlCharacters);
    }
    let width = UnicodeWidthStr::width(alias);
    if width > MAX_ALIAS_WIDTH {
        return Err(AliasProblem::TooWide(width));
    }
    Ok(alias.to_string())
}

/// Check that the alias of the Machine `name` stands for no other one of `machines`, which have
/// their aliases next to their names. Of two with the same alias, the one whose name comes first
/// keeps it.
pub fn guard_own_alias(
    name: &str,
    alias: &str,
    machines: &BTreeMap<&str, Option<&str>>,
) -> Result<(), AliasProblem> {
    let mut before = machines.range(..name);
    if let Some((other, _)) = before.find(|(_, taken)| **taken == Some(alias)) {
        return Err(AliasProblem::Taken {
            alias: alias.to_string(),
            other: other.to_string(),
        });
    }
    if alias != name && machines.contains_key(alias) {
        return Err(AliasProblem::NameOfAnother(alias.to_string()));
    }
    Ok(())
}

/// Those of these aliases, by the names of their Machines, that the settings would take as well.
/// They come from another computer.
pub fn valid_aliases(aliases: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let read = |(name, alias): (&String, &String)| (name.clone(), machine_alias(alias).ok());
    let read: BTreeMap<String, Option<String>> = aliases.iter().map(read).collect();
    let machines = read.iter();
    let machines = machines.map(|(name, alias)| (name.as_str(), alias.as_deref()));
    let machines = machines.collect();
    let own = read.iter().filter_map(|(name, alias)| {
        let alias = alias.as_ref()?;
        guard_own_alias(name, alias, &machines).ok()?;
        Some((name.clone(), alias.clone()))
    });
    own.collect()
}

/// The name of a Machine as somebody wrote it, or what is wrong with it.
pub fn machine_name(text: &str) -> Result<String, DomainError> {
    let name = text.trim();
    let is_allowed =
        |symbol: char| symbol.is_ascii_lowercase() || symbol.is_ascii_digit() || symbol == '-';
    if name.is_empty() || name.len() > LONGEST || !name.chars().all(is_allowed) {
        return Err(DomainError::InvalidMachineName);
    }
    Ok(name.to_string())
}

/// A Machine as the Hub last described it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Machine {
    pub id: String,
    pub name: String,
    /// Such as `macos-aarch64`. Nobody knows it before the Machine has connected.
    pub platform: Option<String>,
    pub program_version: Option<String>,
    pub last_seen_at: Option<Timestamp>,
    pub online: bool,
    /// Whether it has a Live Connection. `None` if the Hub does not say it, and also in the list
    /// that was recorded: this is only certain right after the Hub was asked.
    pub is_live: Option<bool>,
    /// Since when it has been online without a Live Connection, as far as this computer has
    /// heard. `None` also if the Hub does not say whether it has one.
    pub without_live_since: Option<Timestamp>,
    /// That the human has said that it is not there. The Hub knows nothing of it.
    pub away: Option<Away>,
    /// That it is not there or was not a moment ago, as far as this computer has heard.
    pub absence: Option<Absence>,
}

/// The connection of this computer to the Hub, without what is secret about it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HubLink {
    /// The Machine that this computer is.
    pub machine_id: String,
    pub name: String,
    /// Whether it may add other Machines and remove them.
    pub can_invite: bool,
    /// When the Hub last sent the list of the Machines.
    pub listed_at: Option<Timestamp>,
    /// Why this computer does not try to reach the Hub any more.
    pub stopped: Option<HubStop>,
    /// The build of herdr-scrum that recorded an [`HubStop::Unusable`] stop. Another build tries
    /// once more, and records itself if the Hub refuses again.
    pub stopped_version: Option<String>,
    /// In the order of their names. This computer is one of them.
    pub machines: Vec<Machine>,
}

/// What does not get better by trying again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HubStop {
    /// The Hub does not accept the token of this Machine (any more).
    Revoked,
    /// The Hub does not know this version of the protocol, which this computer spoke then.
    Protocol(u32),
    /// The Hub refused what this computer asked for good, or what answers is not a Hub for
    /// herdr-scrum, such as another 4xx than a temporary one or another address.
    Unusable { reason: String },
}

/// Where a Machine is, for somebody who wants to give it work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    /// It is this computer.
    Here,
    Online,
    Offline(SignedDuration),
    /// It has been invited, and nobody has used its connection code yet.
    NeverConnected,
    /// This computer has not heard from the Hub lately.
    Unknown,
    /// The Hub does not know a Machine of this name (any more).
    NotRegistered,
}

impl HubLink {
    pub fn machine(&self, name: &str) -> Option<&Machine> {
        self.machines.iter().find(|machine| machine.name == name)
    }

    pub fn is_this(&self, name: &str) -> bool {
        self.name == name
    }

    /// Whether the list of the Machines still says how they are `now`.
    pub fn is_current(&self, now: Timestamp) -> bool {
        self.listed_at
            .is_some_and(|at| now.duration_since(at) <= LIST_IS_OLD)
    }

    /// Whether the Hub, which is asked `now`, has nothing to say that is worth recording: it
    /// said the same a moment ago, except for when it last heard from a Machine that is
    /// online, and what only [`Self::go_on`] knows. All open boards load everything again
    /// whenever something is recorded.
    pub fn is_the_same(
        &self,
        name: &str,
        can_invite: bool,
        machines: &[Machine],
        now: Timestamp,
    ) -> bool {
        let without_time = |machine: &Machine| Machine {
            last_seen_at: machine.last_seen_at.filter(|_| !machine.online),
            is_live: None,
            without_live_since: machine.without_live_since.map(|_| Timestamp::UNIX_EPOCH),
            away: None,
            absence: None,
            ..machine.clone()
        };
        let is_recent =
            |at| (SignedDuration::ZERO..LIST_IS_RECENT).contains(&now.duration_since(at));
        self.listed_at.is_some_and(is_recent)
            && self.stopped.is_none()
            && (self.name.as_str(), self.can_invite) == (name, can_invite)
            && self
                .machines
                .iter()
                .map(without_time)
                .eq(machines.iter().map(without_time))
    }

    /// The Machines as the Hub has listed them `now`, after this list: one that was without a
    /// Live Connection then as well has been so since that time, and so it is with one that was
    /// [not there](Absence::after).
    ///
    /// If the list before is old, nobody knows what was in between, and the time starts anew.
    pub fn go_on(&self, machines: &[Machine], now: Timestamp) -> Vec<Machine> {
        let known_at = self.listed_at.filter(|_| self.is_current(now));
        let mut machines = machines.to_vec();
        for machine in &mut machines {
            let before = self.machines.iter().find(|it| it.id == machine.id);
            if machine.without_live_since.is_some() {
                let earlier = before.filter(|_| known_at.is_some());
                let earlier = earlier.and_then(|before| before.without_live_since);
                // The clock may have been set back.
                let earlier = earlier.filter(|since| *since <= now);
                machine.without_live_since = earlier.or(machine.without_live_since);
            }
            machine.absence = Absence::after(before, known_at, machine, now);
        }
        machines
    }

    /// That the human has said that another Machine is not there.
    pub fn away(&self, name: &str) -> Option<Away> {
        self.machine(name)?.away
    }

    /// Since when another Machine has not been there, also if it is online again just now: that
    /// can be a laptop which wakes up for a moment. `None` as long as this may be a mistake, see
    /// [`Absence`].
    pub fn absent_since(&self, name: &str) -> Option<Timestamp> {
        let absence = self.machine(name)?.absence?;
        absence.is_certain(self.listed_at?).then_some(absence.since)
    }

    /// Since when another Machine is online again that has not been there, as long as that may be
    /// only for a moment.
    pub fn back_since(&self, name: &str, now: Timestamp) -> Option<Timestamp> {
        let back_since = self.machine(name)?.absence?.back_since?;
        (self.presence(name, now) == Presence::Online).then_some(back_since)
    }

    /// Whether another Machine has not been there for `long` by `now`, and is not at the moment.
    pub fn has_been_absent_for(&self, name: &str, long: SignedDuration, now: Timestamp) -> bool {
        matches!(self.presence(name, now), Presence::Offline(_))
            && self
                .absent_since(name)
                .is_some_and(|since| now.duration_since(since) >= long)
    }

    /// Since when another Machine that is online has been without a Live Connection, if that is
    /// more than a [short break](SHORT_BREAK). Until it has one, it is up to a minute late.
    pub fn late_since(&self, name: &str, now: Timestamp) -> Option<Timestamp> {
        let since = self.machine(name)?.without_live_since?;
        let is_late = self.presence(name, now) == Presence::Online
            && now.duration_since(since) >= SHORT_BREAK;
        is_late.then_some(since)
    }

    pub fn presence(&self, name: &str, now: Timestamp) -> Presence {
        if self.is_this(name) {
            return Presence::Here;
        }
        let Some(machine) = self.machine(name) else {
            return Presence::NotRegistered;
        };
        match machine.last_seen_at {
            None => Presence::NeverConnected,
            Some(_) if !self.is_current(now) => Presence::Unknown,
            Some(_) if machine.online => Presence::Online,
            Some(at) => Presence::Offline(now.duration_since(at).max(SignedDuration::ZERO)),
        }
    }
}

#[cfg(test)]
impl HubLink {
    /// This computer is `mini`. The list came at `now`, when `air` was online and `studio`
    /// had been offline for 12 minutes. Nobody has used the connection code of `vps`.
    pub fn sample(now: Timestamp) -> Self {
        let machine = |name: &str, seen: Option<i64>| Machine {
            id: format!("m_{name}"),
            name: name.to_string(),
            last_seen_at: seen.map(|minutes| now - SignedDuration::from_mins(minutes)),
            online: seen.is_some_and(|minutes| minutes < 2),
            ..Machine::default()
        };
        Self {
            machine_id: "m_mini".to_string(),
            name: "mini".to_string(),
            can_invite: true,
            listed_at: Some(now),
            stopped: None,
            stopped_version: None,
            machines: vec![
                machine("air", Some(0)),
                machine("mini", Some(0)),
                machine("studio", Some(12)),
                machine("vps", None),
            ],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_has_only_lowercase_letters_digits_and_hyphens() {
        let longest = "m".repeat(32);
        for name in ["mini", "m4-pro", "7", &longest] {
            assert_eq!(machine_name(name).as_deref(), Ok(name));
        }
        assert_eq!(machine_name(" mini ").as_deref(), Ok("mini"));

        let too_long = "m".repeat(33);
        for name in [
            "", "  ", "Mini", "mac mini", "mini_2", "主机", "é", &too_long,
        ] {
            assert_eq!(
                machine_name(name),
                Err(DomainError::InvalidMachineName),
                "{name}"
            );
        }
    }

    /// The messages, and that the settings refuse the same, are tested with the config.
    #[test]
    fn aliases_from_elsewhere_count_only_if_the_settings_would_take_them() {
        let valid = |aliases: &[(&str, &str)]| {
            let aliases = aliases.iter();
            let aliases = aliases.map(|(name, alias)| (name.to_string(), alias.to_string()));
            let valid = valid_aliases(&aliases.collect()).into_iter();
            let valid = valid.map(|(name, alias)| format!("{name}={alias}"));
            valid.collect::<Vec<_>>()
        };
        let widest = "一二三四五六七八九十";
        let too_wide = format!("{widest}a");
        assert_eq!(
            valid(&[("air", "  M6 主机 "), ("mini", widest)]),
            ["air=M6 主机".to_string(), format!("mini={widest}")]
        );
        for wrong in ["", "   ", "a\tb", "a\u{1b}[31mb", "a\nb", &too_wide] {
            assert_eq!(
                valid(&[("air", wrong), ("mini", "M4")]),
                ["mini=M4"],
                "{wrong:?}"
            );
        }
        // The one that is wrong is the one that the settings complain about.
        assert_eq!(valid(&[("air", "M4"), ("mini", " M4")]), ["air=M4"]);
        assert_eq!(valid(&[("air", "mini"), ("mini", "M4")]), ["mini=M4"]);
        assert_eq!(valid(&[("air", "mini"), ("mini", "")]), [""; 0]);
        assert_eq!(valid(&[("air", "air")]), ["air=air"]);
    }

    #[test]
    fn a_list_is_recorded_again_if_it_is_news_or_half_a_minute_old() {
        let now: Timestamp = "2026-12-28T12:00:00Z".parse().expect("a time");
        let link = HubLink::sample(now);
        let same = |later: i64, change: &dyn Fn(&mut Vec<Machine>)| {
            let now = now + SignedDuration::from_secs(later);
            let mut machines = link.machines.clone();
            change(&mut machines);
            link.is_the_same("mini", true, &machines, now)
        };
        // The Hub hears from `air` all the time.
        let seen = |machines: &mut Vec<Machine>| machines[0].last_seen_at = Some(Timestamp::now());
        assert!(same(0, &|_| {}) && same(29, &seen));
        assert!(!same(30, &|_| {}));
        assert!(!same(-1, &|_| {}), "the clock was set back");
        assert!(!same(2, &|machines| machines[0].online = false));
        assert!(!same(2, &|machines| machines[2].last_seen_at = Some(now)));
        assert!(!same(2, &|machines| machines.truncate(3)));
        assert!(!same(2, &|machines| machines[0].without_live_since = Some(now)));

        assert!(!link.is_the_same("other", true, &link.machines, now));
        assert!(!link.is_the_same("mini", false, &link.machines, now));
        let stopped = HubLink {
            stopped: Some(HubStop::Revoked),
            ..link.clone()
        };
        assert!(!stopped.is_the_same("mini", true, &link.machines, now));
    }

    #[test]
    fn a_machine_is_late_after_two_minutes_without_a_live_connection() {
        let begun: Timestamp = "2026-12-28T12:00:00Z".parse().expect("a time");
        let at = |seconds| begun + SignedDuration::from_secs(seconds);
        /// What the Hub says at that moment: `air` and this computer are online without one.
        fn listed(now: Timestamp) -> Vec<Machine> {
            let mut machines = HubLink::sample(now).machines;
            for machine in machines.iter_mut().filter(|machine| machine.online) {
                machine.without_live_since = Some(now);
            }
            machines
        }
        let hear = |link: &mut HubLink, now, machines: &[Machine]| {
            link.machines = link.go_on(machines, now);
            link.listed_at = Some(now);
        };
        let mut link = HubLink::sample(begun);
        for seconds in [0, 60, 119] {
            assert_eq!(link.late_since("air", at(seconds)), None);
            hear(&mut link, at(seconds), &listed(at(seconds)));
        }
        assert_eq!(link.late_since("air", at(119)), None);
        assert_eq!(link.late_since("air", at(120)), Some(begun));
        assert_eq!(link.presence("air", at(120)), Presence::Online);
        for name in ["mini", "studio", "vps", "old"] {
            assert_eq!(link.late_since(name, at(120)), None, "{name}");
        }
        assert_eq!(link.late_since("air", at(270)), None, "the list is old");
        let mut offline = link.clone();
        offline.machines[0].online = false;
        assert_eq!(offline.late_since("air", at(120)), None);

        // It has one again, and then another break.
        let mut back = link.clone();
        hear(&mut back, at(180), &HubLink::sample(at(180)).machines);
        assert_eq!(back.late_since("air", at(180)), None);
        hear(&mut back, at(240), &listed(at(240)));
        assert_eq!(back.late_since("air", at(359)), None);
        assert_eq!(back.late_since("air", at(360)), Some(at(240)));

        // This computer slept. The other one may have had a connection all the time.
        let mut slept = link.clone();
        hear(&mut slept, at(3600), &listed(at(3600)));
        assert_eq!(slept.late_since("air", at(3719)), None);
        // The clock was set back, and must not have to catch up first.
        hear(&mut link, at(-3600), &listed(at(-3600)));
        assert_eq!(link.late_since("air", at(-3480)), Some(at(-3600)));
    }

    #[test]
    fn only_a_recent_list_says_who_is_offline() {
        let at = |text: &str| text.parse::<Timestamp>().expect("a time");
        let machine = |name: &str, last_seen_at: Option<&str>, online: bool| Machine {
            name: name.to_string(),
            last_seen_at: last_seen_at.map(at),
            online,
            ..Machine::default()
        };
        let link = HubLink {
            name: "mac".to_string(),
            listed_at: Some(at("2026-12-28T12:00:00Z")),
            machines: vec![
                machine("air", Some("2026-12-28T11:48:00Z"), false),
                machine("mac", Some("2026-12-28T12:00:00Z"), true),
                machine("mini", Some("2026-12-28T11:59:30Z"), true),
                machine("new", None, false),
                // The clock of the Hub may be ahead of the one here.
                machine("vps", Some("2026-12-28T12:09:00Z"), false),
            ],
            ..HubLink::default()
        };
        let now = at("2026-12-28T12:02:30Z");
        let minutes = SignedDuration::from_mins;
        for (name, soon, later) in [
            ("mac", Presence::Here, Presence::Here),
            ("mini", Presence::Online, Presence::Unknown),
            (
                "air",
                Presence::Offline(minutes(14) + SignedDuration::from_secs(30)),
                Presence::Unknown,
            ),
            ("vps", Presence::Offline(minutes(0)), Presence::Unknown),
            ("new", Presence::NeverConnected, Presence::NeverConnected),
            ("old", Presence::NotRegistered, Presence::NotRegistered),
        ] {
            assert_eq!(link.presence(name, now), soon, "{name}");
            let now = now + SignedDuration::from_secs(1);
            assert_eq!(link.presence(name, now), later, "{name}");
        }
    }
}
