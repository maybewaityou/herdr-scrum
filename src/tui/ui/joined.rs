//! What the header says about the board of another Machine: whether it can be changed here, whose
//! it is, and how old the copy is that it is shown from.

use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};

use super::i18n::{fill, lasted_label, tr};
use super::status_text::{StatusText, status_text};
use crate::domain::{HubLink, HubStop, Presence};
use crate::service::joined_boards::{CopyTrouble, MayChange};
use crate::service::live_connection::LiveState;
use crate::store::migrations::SCHEMA_VERSION;
use crate::tui::app::{BoardView, JoinedView, Lasted};

/// How new copies come in, as far as this computer knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Supply {
    Works,
    MainIsOffline(SignedDuration),
    /// The Hub cannot be reached, since then if that is known.
    HubIsAway(Option<SignedDuration>),
    /// Somebody has to do something about it, see [`joined_problem`].
    Stopped,
}

/// A part of the header, in the longest form that fits, and whether it needs attention.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinedLabel {
    /// The longest one first.
    pub texts: Vec<String>,
    /// Shorter forms that keep the warning, the longest one first. Empty if all is well.
    pub warnings: Vec<String>,
    pub is_warning: bool,
}

fn supply(joined: &JoinedView, now: Timestamp) -> Supply {
    let stopped = joined.hub.as_ref().is_some_and(|hub| hub.stopped.is_some());
    if joined.trouble.is_some() || stopped || nobody_asks(joined) {
        return Supply::Stopped;
    }
    let since = |at: Option<Timestamp>| at.map(|at| now.duration_since(at));
    if joined.live.state == LiveState::Disconnected {
        return Supply::HubIsAway(since(joined.live.since));
    }
    let main = joined.hub.as_ref().map(|hub| {
        let presence = hub.presence(&joined.main_machine, now);
        (presence, hub.listed_at)
    });
    match main {
        Some((Presence::Offline(lasted), _)) => Supply::MainIsOffline(lasted),
        Some((Presence::Unknown, listed_at)) => Supply::HubIsAway(since(listed_at)),
        _ => Supply::Works,
    }
}

/// Whether nothing on this computer gets new copies.
fn nobody_asks(joined: &JoinedView) -> bool {
    joined.live.state == LiveState::Off && !joined.timer_runs
}

/// Whether new copies still come in, so that the board shows how it is now.
pub(super) fn copy_is_current(joined: &JoinedView, now: Timestamp) -> bool {
    supply(joined, now) == Supply::Works
}

pub fn joined_label(view: &BoardView, joined: &JoinedView, now: Timestamp) -> JoinedLabel {
    let machine = view.display_name(&joined.main_machine).to_string();
    let access = tr(match joined.may_change {
        MayChange::Yes => "editable",
        MayChange::No | MayChange::MainIsTooOld => "read-only",
    });
    let supply = supply(joined, now);
    let lasted = |lasted| lasted_label(Lasted::since_contact(lasted));

    let mut main = fill("main machine {}", &[&machine]);
    let mut name = machine.clone();
    let state = match supply {
        Supply::Works => None,
        Supply::MainIsOffline(since) => {
            let of = [machine.clone(), lasted(since)];
            main = fill("main machine {} offline {}", &of);
            name = fill("{} offline {}", &of);
            None
        }
        Supply::HubIsAway(Some(since)) => Some(fill("hub out of reach for {}", &[lasted(since)])),
        Supply::HubIsAway(None) => Some(tr("hub out of reach").to_string()),
        Supply::Stopped => Some(tr("not updated").to_string()),
    };
    let age = match joined.made_at {
        None => tr("no copy yet").to_string(),
        Some(at) if supply == Supply::Works => ago(now.duration_since(at)),
        Some(at) => fill("as of {}", &[clock(at, now)]),
    };

    let warnings = match supply {
        Supply::Works => Vec::new(),
        Supply::MainIsOffline(since) => {
            let offline = fill("offline {}", &[lasted(since)]);
            let offline_short = tr("offline").to_string();
            let form = |parts: &[&str]| parts.join(DOT);
            vec![
                form(&[access, &main, &age]),
                form(&[access, &name, &age]),
                form(&[access, &offline, &age]),
                form(&[access, &offline_short, &age]),
                form(&[access, &offline]),
                form(&[access, &offline_short]),
            ]
        }
        Supply::HubIsAway(since) => {
            let full = state.clone().expect("a state");
            let short = tr("hub out of reach").to_string();
            let tiny = tr("hub down").to_string();
            let form = |parts: &[&str]| parts.join(DOT);
            let mut forms = vec![
                form(&[access, &main, &full, &age]),
                form(&[access, &name, &full, &age]),
                form(&[access, &full, &age]),
            ];
            if since.is_some() {
                forms.push(form(&[access, &short, &age]));
                forms.push(form(&[access, &full]));
            }
            forms.push(form(&[access, &short]));
            forms.push(form(&[access, &tiny]));
            forms
        }
        Supply::Stopped => {
            let full = state.as_deref().expect("a state");
            let form = |parts: &[&str]| parts.join(DOT);
            vec![
                form(&[access, &main, full, &age]),
                form(&[access, &name, full, &age]),
                form(&[access, full, &age]),
                form(&[access, full]),
            ]
        }
    };

    let (access, age) = (Some(access.to_string()), Some(age));
    let texts = [
        [&access, &Some(main), &state, &age],
        [&access, &Some(name), &state, &age],
        [&access, &None, &state, &age],
        [&access, &None, &None, &age],
        [&access, &None, &None, &None],
    ];
    let texts = texts.map(|parts| {
        let parts: Vec<&str> = parts.into_iter().flatten().map(String::as_str).collect();
        parts.join(DOT)
    });
    JoinedLabel {
        texts: texts.into(),
        warnings,
        is_warning: supply != Supply::Works,
    }
}

const DOT: &str = " · ";

fn ago(age: SignedDuration) -> String {
    // The clocks of two computers are never quite the same.
    match age.as_secs().max(0) {
        seconds @ ..60 => fill("{}s ago", &[seconds.to_string()]),
        _ => fill("{} ago", &[lasted_label(Lasted::of(age))]),
    }
}

/// The local time, with the day unless it is today.
pub(super) fn clock(at: Timestamp, now: Timestamp) -> String {
    let [at, now] = [at, now].map(|time| time.to_zoned_datetime(TimeZone::system()));
    let format = if at.date() == now.date() {
        "%H:%M"
    } else if at.year() == now.year() {
        "%m-%d %H:%M"
    } else {
        "%Y-%m-%d %H:%M"
    };
    at.strftime(format).to_string()
}

/// What has to be done here before there is anything new.
pub(super) fn joined_problem(view: &BoardView, joined: &JoinedView) -> Option<StatusText> {
    let machine = view.display_name(&joined.main_machine);
    match joined
        .hub
        .as_ref()
        .and_then(|hub: &HubLink| hub.stopped.as_ref())
    {
        Some(HubStop::Revoked) => {
            return Some(status_text!(
                "the hub does not accept this computer any more; run `herdr-scrum hub connect` \
                 with a new connection code"
            ));
        }
        Some(HubStop::Protocol(_)) => {
            return Some(status_text!(
                "the hub does not know this version of herdr-scrum; `herdr-scrum hub status` \
                 says more"
            ));
        }
        Some(HubStop::Unusable { .. }) => {
            return Some(status_text!(
                "the hub cannot be used any more; `herdr-scrum hub status` says what to do"
            ));
        }
        None => {}
    }
    let trouble = joined.trouble.as_ref().map(|trouble| match trouble {
        CopyTrouble::Newer { program, schema } => status_text!(
            "{} has herdr-scrum {} (database version {}), which is newer than {} here ({}); \
             update the plugin on this computer",
            machine,
            program,
            schema,
            env!("CARGO_PKG_VERSION"),
            SCHEMA_VERSION
        ),
        CopyTrouble::NotJoined => status_text!(
            "the hub does not show this board here any more; `herdr-scrum boards join` joins it \
             again if it is still shared, `herdr-scrum boards leave` ends it here"
        ),
        CopyTrouble::WrongSignature => status_text!(
            "a new copy was not accepted: its signature is wrong, so it is not from {}",
            machine
        ),
        CopyTrouble::Damaged => status_text!("a new copy was not accepted: it is damaged"),
        CopyTrouble::Older => {
            status_text!("a copy was not accepted: it is older than the one here")
        }
        CopyTrouble::Other(error) => status_text!("no new copy: {}", error),
    });
    trouble.or_else(|| match joined.live.state {
        LiveState::Off if nobody_asks(joined) => Some(status_text!(
            "run `herdr-scrum watch install` to have this board updated: `hub run` does not run here"
        )),
        LiveState::Off => Some(status_text!(
            "new copies only arrive once a minute; `herdr-scrum watch install` has them arrive \
             within seconds"
        )),
        LiveState::Connected | LiveState::Disconnected => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Sprint, SprintProgress};
    use crate::tui::app::NoCards;
    use crate::tui::ui::draw;
    use crate::tui::ui::i18n::{Locale, TEST_LOCALE};
    use crate::tui::ui::test_support::*;

    fn joined_board() -> BoardView {
        let mut view = sample_view();
        view.status = StatusText::default();
        show_joined(&mut view, "mac");
        view
    }

    /// A joined board with an active sprint that ends in three days.
    fn sprinting_joined_board() -> BoardView {
        let mut view = joined_board();
        let today = jiff::ZonedDateTime::now().date();
        let day = |offset: i64| {
            today
                .checked_add(jiff::Span::new().days(offset))
                .expect("a date")
                .to_string()
        };
        let sprint = Sprint {
            name: "sprint-12".to_string(),
            starts_on: day(-11),
            ends_on: day(2),
            ..burndown_sprint()
        };
        view.sprints = vec![sprint.clone()];
        view.sprint = Some(sprint);
        view.progress = Some(SprintProgress::Points {
            done: 12,
            total: 40,
        });
        view
    }

    /// The first row of the board, without its frame.
    fn title_at(view: &BoardView, width: u16, height: u16) -> String {
        let rows = rows(view, width, height);
        rows[0].trim_matches(['┌', '─', '┐']).trim().to_string()
    }

    #[test]
    fn a_narrow_window_says_whether_the_board_can_be_changed_from_here() {
        for (may_change, locale, access, other, progress) in [
            (
                MayChange::No,
                Locale::En,
                "read-only",
                "editable",
                "12/40pt",
            ),
            (MayChange::No, Locale::Zh, "只读", "可以修改", "12/40点"),
            (
                MayChange::Yes,
                Locale::En,
                "editable",
                "read-only",
                "12/40pt",
            ),
            (MayChange::Yes, Locale::Zh, "可以修改", "只读", "12/40点"),
        ] {
            TEST_LOCALE.set(Some(locale));
            let mut view = sprinting_joined_board();
            joined(&mut view).may_change = may_change;
            for (width, height) in [(40, 12), (34, 12)] {
                let shown = title_at(&view, width, height);
                assert!(shown.contains(access), "{width}x{height}: {shown}");
                assert!(!shown.contains(other), "{width}x{height}: {shown}");
                assert!(shown.contains(progress), "{width}x{height}: {shown}");
            }
        }
    }

    #[test]
    fn a_narrow_window_still_says_when_the_main_machine_is_offline() {
        for (may_change, locale, access, offline) in [
            (MayChange::No, Locale::En, "read-only", "offline"),
            (MayChange::No, Locale::Zh, "只读", "离线"),
            (MayChange::Yes, Locale::En, "editable", "offline"),
            (MayChange::Yes, Locale::Zh, "可以修改", "离线"),
        ] {
            TEST_LOCALE.set(Some(locale));
            let mut view = sprinting_joined_board();
            joined(&mut view).may_change = may_change;
            let now = view.now;
            let main = &mut joined(&mut view).hub.as_mut().expect("connected").machines[0];
            main.online = false;
            main.last_seen_at = Some(now - MINUTE * 5);
            for (width, height) in [(40, 12), (34, 12)] {
                let shown = title_at(&view, width, height);
                assert!(shown.contains(access), "{width}x{height}: {shown}");
                assert!(shown.contains(offline), "{width}x{height}: {shown}");
            }
        }
    }

    #[test]
    fn a_narrow_window_keeps_the_warning_that_the_copy_is_stale() {
        for (may_change, locale, access, stale, hub, hub_short) in [
            (
                MayChange::No,
                Locale::En,
                "read-only",
                "not updated",
                "hub out of reach",
                "hub down",
            ),
            (
                MayChange::No,
                Locale::Zh,
                "只读",
                "内容不会更新",
                "连不上同步服务",
                "同步断开",
            ),
            (
                MayChange::Yes,
                Locale::En,
                "editable",
                "not updated",
                "hub out of reach",
                "hub down",
            ),
            (
                MayChange::Yes,
                Locale::Zh,
                "可以修改",
                "内容不会更新",
                "连不上同步服务",
                "同步断开",
            ),
        ] {
            TEST_LOCALE.set(Some(locale));
            // No timer runs, so the copy is not updated.
            let mut stopped = sprinting_joined_board();
            joined(&mut stopped).may_change = may_change;
            joined(&mut stopped).live.state = LiveState::Off;
            joined(&mut stopped).timer_runs = false;
            let shown = title_at(&stopped, 40, 12);
            assert!(shown.contains(access), "{shown}");
            assert!(shown.contains(stale), "{shown}");
            let shown = title_at(&stopped, 34, 12);
            assert!(shown.contains(access), "{shown}");
            assert!(shown.contains(stale), "{shown}");

            // The hub is out of reach.
            let mut away = sprinting_joined_board();
            joined(&mut away).may_change = may_change;
            let now = away.now;
            joined(&mut away).live.state = LiveState::Disconnected;
            joined(&mut away).live.since = Some(now - MINUTE * 2);
            let shown = title_at(&away, 40, 12);
            assert!(shown.contains(access), "{shown}");
            assert!(shown.contains(hub) || shown.contains(hub_short), "{shown}");
            let shown = title_at(&away, 34, 12);
            assert!(shown.contains(access), "{shown}");
            assert!(shown.contains(hub) || shown.contains(hub_short), "{shown}");
        }
    }

    #[test]
    fn wide_joined_headers_and_local_boards_do_not_change() {
        let expected = [
            (
                Locale::En,
                MayChange::No,
                "Scrum   read-only · main machine mac · 3s ago  ·  Curre…  ·  12/40pt · 3d le…",
                "Scrum   Curre…  ·  12/40pt · 3d left",
                "Scrum   demo  ·  Current work  ·  sprint-12 · 12/40pt · 3d left",
            ),
            (
                Locale::En,
                MayChange::Yes,
                "Scrum   editable · main machine mac · 3s ago  ·  Curren…  ·  12/40pt · 3d le…",
                "Scrum   Curre…  ·  12/40pt · 3d left",
                "Scrum   demo  ·  Current work  ·  sprint-12 · 12/40pt · 3d left",
            ),
            (
                Locale::Zh,
                MayChange::No,
                "Scrum   只读 · 主机 mac · 3 秒前  ·  当前工作  ·  12/40点 · 剩 3 天",
                "Scrum   当前…  ·  12/40点 · 剩 3 天",
                "Scrum   demo  ·  当前工作  ·  sprint-12 · 12/40点 · 剩 3 天",
            ),
            (
                Locale::Zh,
                MayChange::Yes,
                "Scrum   可以修改 · 主机 mac · 3 秒前  ·  当前工作  ·  12/40点 · 剩 3 天",
                "Scrum   当前…  ·  12/40点 · 剩 3 天",
                "Scrum   demo  ·  当前工作  ·  sprint-12 · 12/40点 · 剩 3 天",
            ),
        ];
        for (locale, may_change, at_80, local_at_40, local_at_80) in expected {
            TEST_LOCALE.set(Some(locale));
            let mut view = sprinting_joined_board();
            joined(&mut view).may_change = may_change;
            assert_eq!(title_at(&view, 80, 12), at_80);
            let wide = title_at(&view, 120, 12);
            let access = match (locale, may_change) {
                (Locale::En, MayChange::No) => "read-only · main machine mac · 3s ago",
                (Locale::En, MayChange::Yes) => "editable · main machine mac · 3s ago",
                (Locale::Zh, MayChange::No) => "只读 · 主机 mac · 3 秒前",
                (Locale::Zh, MayChange::Yes) => "可以修改 · 主机 mac · 3 秒前",
                _ => unreachable!(),
            };
            assert!(wide.contains(access), "{wide}");
            let progress = match locale {
                Locale::En => "12/40pt · 3d left",
                Locale::Zh => "12/40点 · 剩 3 天",
            };
            assert!(wide.contains(progress), "{wide}");

            let mut local = sprinting_joined_board();
            local.joined = None;
            assert_eq!(title_at(&local, 40, 12), local_at_40);
            assert_eq!(title_at(&local, 80, 12), local_at_80);
        }
    }

    fn joined(view: &mut BoardView) -> &mut JoinedView {
        view.joined.as_mut().expect("joined")
    }

    fn rows(view: &BoardView, width: u16, height: u16) -> Vec<String> {
        let cells = screen_cells(width, height, |frame| draw(frame, view));
        cells.iter().map(|row| row.concat()).collect()
    }

    /// The title without its frame, and the status line.
    fn header(view: &BoardView, width: u16) -> [String; 2] {
        let rows = rows(view, width, 24);
        let title = rows[0].trim_matches(['┌', '─', '┐']).trim();
        [
            title.to_string(),
            rows[1].trim_matches(['│', ' ']).to_string(),
        ]
    }

    const MINUTE: SignedDuration = SignedDuration::from_mins(1);

    /// What has happened, and what the header says about it in both languages.
    type Case = (fn(&mut BoardView), [&'static str; 2], [&'static str; 2]);

    #[test]
    fn the_header_says_whose_board_it_is_how_old_it_is_and_what_is_wrong() {
        let cases: Vec<Case> = vec![
            (
                |_| {},
                [
                    "read-only · main machine mac · 3s ago",
                    "只读 · 主机 mac · 3 秒前",
                ],
                ["", ""],
            ),
            (
                |view| joined(view).made_at = Some(view.now - MINUTE * 150),
                [
                    "read-only · main machine mac · 2h ago",
                    "只读 · 主机 mac · 2小时前",
                ],
                ["", ""],
            ),
            (
                |view| joined(view).made_at = None,
                [
                    "read-only · main machine mac · no copy yet",
                    "只读 · 主机 mac · 还没有副本",
                ],
                ["", ""],
            ),
            (
                |view| {
                    let now = view.now;
                    let shown = joined(view);
                    shown.made_at = Some(now - MINUTE * 3);
                    let main = &mut shown.hub.as_mut().expect("connected").machines[0];
                    main.online = false;
                    main.last_seen_at = Some(now - MINUTE * 5);
                },
                [
                    "read-only · main machine mac offline 5m · as of 14:02",
                    "只读 · 主机 mac 离线 5分钟 · 内容截至 14:02",
                ],
                ["", ""],
            ),
            (
                |view| {
                    let now = view.now;
                    let live = &mut joined(view).live;
                    live.state = LiveState::Disconnected;
                    live.since = Some(now - MINUTE * 2);
                },
                [
                    "read-only · main machine mac · hub out of reach for 2m · as of 14:04",
                    "只读 · 主机 mac · 连不上同步服务 2分钟 · 内容截至 14:04",
                ],
                ["", ""],
            ),
            // In the first minute, as for the age of the copy.
            (
                |view| {
                    let now = view.now;
                    let main = &mut joined(view).hub.as_mut().expect("connected").machines[0];
                    main.online = false;
                    main.last_seen_at = Some(now - SignedDuration::from_secs(12));
                },
                [
                    "read-only · main machine mac offline 12s · as of 14:04",
                    "只读 · 主机 mac 离线 12秒 · 内容截至 14:04",
                ],
                ["", ""],
            ),
            (
                |view| {
                    let now = view.now;
                    let live = &mut joined(view).live;
                    live.state = LiveState::Disconnected;
                    live.since = Some(now - SignedDuration::from_secs(59));
                },
                [
                    "read-only · main machine mac · hub out of reach for 59s · as of 14:04",
                    "只读 · 主机 mac · 连不上同步服务 59秒 · 内容截至 14:04",
                ],
                ["", ""],
            ),
            // The process is alive, but the list of the Machines is too old to say who is.
            (
                |view| {
                    let now = view.now;
                    let hub = joined(view).hub.as_mut().expect("connected");
                    hub.listed_at = Some(now - MINUTE * 20);
                },
                [
                    "read-only · main machine mac · hub out of reach for 20m · as of 14:04",
                    "只读 · 主机 mac · 连不上同步服务 20分钟 · 内容截至 14:04",
                ],
                ["", ""],
            ),
            (
                |view| {
                    let now = view.now;
                    let shown = joined(view);
                    shown.live.state = LiveState::Off;
                    shown.timer_runs = false;
                    // On another day, the time alone would mislead.
                    shown.made_at = Some(now - SignedDuration::from_hours(24));
                },
                [
                    "read-only · main machine mac · not updated · as of 12-25 14:05",
                    "只读 · 主机 mac · 内容不会更新 · 内容截至 12-25 14:05",
                ],
                [
                    "run `herdr-scrum watch install` to have this board updated: `hub run` does not run here",
                    "运行 `herdr-scrum watch install` 才会更新：这台机器上没有运行 `hub run`",
                ],
            ),
            (
                |view| joined(view).live.state = LiveState::Off,
                [
                    "read-only · main machine mac · 3s ago",
                    "只读 · 主机 mac · 3 秒前",
                ],
                [
                    "new copies only arrive once a minute; `herdr-scrum watch install` has them \
                     arrive within seconds",
                    "新的内容每分钟才到达一次；运行 `herdr-scrum watch install` 后几秒内就会到达",
                ],
            ),
            (
                |view| joined(view).trouble = Some(CopyTrouble::WrongSignature),
                [
                    "read-only · main machine mac · not updated · as of 14:04",
                    "只读 · 主机 mac · 内容不会更新 · 内容截至 14:04",
                ],
                [
                    "a new copy was not accepted: its signature is wrong, so it is not from mac",
                    "没有采用新的副本：签名不对，它不是主机 mac 发来的",
                ],
            ),
        ];
        for (happens, labels, problems) in cases {
            for (locale, (label, problem)) in [Locale::En, Locale::Zh]
                .into_iter()
                .zip(labels.into_iter().zip(problems))
            {
                TEST_LOCALE.set(Some(locale));
                let mut view = joined_board();
                happens(&mut view);
                let [title, status] = header(&view, 200);
                assert!(title.contains(&format!("demo · {label}  ·  ")), "{title}");
                assert!(status.starts_with(problem), "{status}");
                if problem.is_empty() {
                    let joined = view.joined.as_ref().expect("joined");
                    assert!(joined_problem(&view, joined).is_none(), "{status}");
                }
            }
        }
    }

    #[test]
    fn the_main_machine_has_its_alias_wherever_it_is_named() {
        let mut view = joined_board();
        let alias = ("mac".to_string(), "Big Mac".to_string());
        view.machine_aliases.extend([alias]);
        assert!(header(&view, 200)[0].contains("· main machine Big Mac · 3s ago"));
        joined(&mut view).trouble = Some(CopyTrouble::WrongSignature);
        assert!(header(&view, 200)[1].contains("so it is not from Big Mac"));
        // The Hub knows it by its name.
        let now = view.now;
        let shown = joined(&mut view);
        shown.trouble = None;
        let main = &mut shown.hub.as_mut().expect("connected").machines[0];
        main.online = false;
        main.last_seen_at = Some(now - MINUTE * 5);
        assert!(header(&view, 200)[0].contains("· main machine Big Mac offline 5m ·"));
    }

    #[test]
    fn whatever_stops_new_copies_is_explained() {
        let newer = CopyTrouble::Newer {
            program: "9.1.0".to_string(),
            schema: 99,
        };
        let here = env!("CARGO_PKG_VERSION");
        let cases: [(Option<CopyTrouble>, Option<HubStop>, String, &str); 7] = [
            (
                Some(newer),
                None,
                format!(
                    "mac has herdr-scrum 9.1.0 (database version 99), which is newer than {here} \
                     here ({SCHEMA_VERSION}); update the plugin on this computer"
                ),
                "9.1.0",
            ),
            (
                Some(CopyTrouble::NotJoined),
                None,
                "the hub does not show this board here any more".to_string(),
                "`herdr-scrum boards join`",
            ),
            (
                Some(CopyTrouble::Damaged),
                None,
                "it is damaged".to_string(),
                "没有采用",
            ),
            (
                Some(CopyTrouble::Older),
                None,
                "it is older than the one here".to_string(),
                "没有采用",
            ),
            (
                Some(CopyTrouble::Other("disk full".to_string())),
                None,
                "no new copy: disk full".to_string(),
                "disk full",
            ),
            (
                None,
                Some(HubStop::Revoked),
                "run `herdr-scrum hub connect` with a new connection code".to_string(),
                "`herdr-scrum hub connect`",
            ),
            (
                None,
                Some(HubStop::Protocol(1)),
                "`herdr-scrum hub status` says more".to_string(),
                "`herdr-scrum hub status`",
            ),
        ];
        for (trouble, stopped, english, chinese) in cases {
            let mut view = joined_board();
            joined(&mut view).trouble = trouble;
            joined(&mut view).hub.as_mut().expect("connected").stopped = stopped;
            for (locale, label, says) in [
                (Locale::En, "not updated · as of 14:04", english.as_str()),
                (Locale::Zh, "内容不会更新 · 内容截至 14:04", chinese),
            ] {
                TEST_LOCALE.set(Some(locale));
                let [title, status] = header(&view, 260);
                assert!(title.contains(label), "{title}");
                assert!(status.contains(says), "{status}");
            }
        }
    }

    #[test]
    fn a_narrow_window_leaves_out_everything_else_first() {
        let mut view = joined_board();
        view.board_name = "a-board-with-quite-a-long-name".to_string();
        view.product_goal = Some("Plan, start and accept work".to_string());
        let titles = |view: &BoardView| [120, 80, 60].map(|it| header(view, it)[0].clone());
        assert_eq!(
            titles(&view),
            [
                "Scrum   a-board-with-quite-a-long-name · read-only · main machine mac · 3s ago  \
                 ·  Current work  ·  no active sprint",
                "Scrum   read-only · mac · 3s ago  ·  Current work  ·  no active sprint",
                "Scrum   read-only  ·  Current work  ·  no active sprint",
            ]
        );
        let now = view.now;
        joined(&mut view).live.state = LiveState::Disconnected;
        joined(&mut view).live.since = Some(now - MINUTE * 2);
        assert_eq!(
            titles(&view),
            [
                "Scrum   read-only · main machine mac · hub out of reach for 2m · as of 14:04  \
                 ·  Current work  ·  no active sprint",
                "Scrum   read-only · as of 14:04  ·  Current work  ·  no active sprint",
                "Scrum   read-only  ·  Current work  ·  no active sprint",
            ]
        );
    }

    #[test]
    fn the_header_says_whether_the_board_can_be_changed_from_here() {
        for (may_change, locale, says) in [
            (MayChange::Yes, Locale::En, "editable · main machine mac · "),
            (MayChange::Yes, Locale::Zh, "可以修改 · 主机 mac · "),
            (MayChange::No, Locale::En, "read-only · main machine mac · "),
            (MayChange::No, Locale::Zh, "只读 · 主机 mac · "),
            (MayChange::MainIsTooOld, Locale::En, "read-only · "),
            (MayChange::MainIsTooOld, Locale::Zh, "只读 · "),
        ] {
            TEST_LOCALE.set(Some(locale));
            let mut view = joined_board();
            joined(&mut view).may_change = may_change;
            let [title, _] = header(&view, 160);
            assert!(title.contains(says), "{title}");
            // It is the last of all this to go.
            let says = says.split(" · ").next().expect("a word");
            let [title, _] = header(&view, 60);
            assert!(title.contains(says), "{title}");
        }
    }

    #[test]
    fn the_age_of_the_copy_counts_up_by_itself() {
        let mut view = joined_board();
        let after = |seconds| SignedDuration::from_secs(seconds);
        let now = view.now;
        assert!(view.advance_to(now + after(1)));
        assert!(header(&view, 160)[0].contains("· 4s ago"));
        assert!(view.advance_to(now + after(60)));
        assert!(header(&view, 160)[0].contains("· 1m ago"));
        assert!(!view.advance_to(now + after(61)), "it says the same");
    }

    #[test]
    fn only_what_needs_attention_stands_out() {
        let mut view = joined_board();
        let is_warning = |view: &BoardView| {
            let joined = view.joined.as_ref().expect("joined");
            joined_label(view, joined, view.now).is_warning
        };
        assert!(!is_warning(&view));
        joined(&mut view).made_at = None;
        assert!(!is_warning(&view), "the first one comes in a moment");
        joined(&mut view).live.state = LiveState::Off;
        joined(&mut view).timer_runs = false;
        assert!(is_warning(&view));
    }

    #[test]
    fn a_clock_that_is_behind_does_not_show_the_future() {
        let mut view = joined_board();
        joined(&mut view).made_at = Some(view.now + MINUTE);
        assert!(header(&view, 160)[0].contains("· 0s ago"));
    }

    #[test]
    fn a_board_without_a_copy_says_what_it_waits_for() {
        for (locale, says) in [
            (
                Locale::En,
                "The board appears here once mac has sent its first copy",
            ),
            (
                Locale::Zh,
                "主机 mac 送来第一份副本之后，看板就会出现在这里",
            ),
        ] {
            TEST_LOCALE.set(Some(locale));
            let mut view = joined_board();
            view.items.clear();
            view.no_items = true;
            joined(&mut view).made_at = None;
            assert_eq!(view.no_cards(), Some(NoCards::NoCopy));
            let shown = rows(&view, 120, 24).join("\n");
            assert!(shown.contains(says), "{shown}");
        }
    }
}
