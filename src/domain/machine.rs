//! Machines, which items are assigned to: their names, and what the Hub says about them.

use jiff::{SignedDuration, Timestamp};

use super::item::DomainError;

const LONGEST: usize = 32;

/// A list of the Machines that is older says nothing any more about who is Offline. The
/// Hub takes a Machine for that after the same time.
const LIST_IS_OLD: SignedDuration = SignedDuration::from_secs(150);

/// A list with nothing new in it is recorded no more often than this.
const LIST_IS_RECENT: SignedDuration = SignedDuration::from_secs(30);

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
    /// In the order of their names. This computer is one of them.
    pub machines: Vec<Machine>,
}

/// What does not get better by trying again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HubStop {
    /// The Hub does not accept the token of this Machine (any more).
    Revoked,
    /// The Hub does not know this version of the protocol, which this computer spoke then.
    Protocol(u32),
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
    /// online. All open boards load everything again whenever something is recorded.
    pub fn is_the_same(
        &self,
        name: &str,
        can_invite: bool,
        machines: &[Machine],
        now: Timestamp,
    ) -> bool {
        let without_time = |machine: &Machine| Machine {
            last_seen_at: machine.last_seen_at.filter(|_| !machine.online),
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

        assert!(!link.is_the_same("other", true, &link.machines, now));
        assert!(!link.is_the_same("mini", false, &link.machines, now));
        let stopped = HubLink {
            stopped: Some(HubStop::Revoked),
            ..link.clone()
        };
        assert!(!stopped.is_the_same("mini", true, &link.machines, now));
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
