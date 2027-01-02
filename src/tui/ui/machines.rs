//! The colours of the Machines, and choosing one for items.

use crossterm::event::{KeyCode, KeyModifiers};
use jiff::Timestamp;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, ListItem, Paragraph};

use super::answers::Answers;
use super::dialogs::{scroll_position, selected_text};
use super::forms::{Button, draw_buttons};
use super::i18n::{fill, lasted_label, tr, translate};
use super::joined::clock;
use super::marks::MACHINE;
use super::theme::{chosen_machine_color, gray, machine_colors, muted_text, red, yellow};
use super::wrap::wrapped;
use super::{
    centered_rect_fixed, clear_popup, discard_question, draw_popup_list, keep_in_range, max_scroll,
    translate_in,
};
use crate::domain::facilitator::{OfflineWork, offline_work};
use crate::domain::{HubLink, Item, MachineColor, Presence, QueuedStart};
use crate::service;
use crate::service::base_branches::not_followed_report;
use crate::tui::app::{
    AwayDialog, BoardView, Lasted, MachineChoice, MachinePicker, Modal, TakeBackDialog, Target,
};

/// The colour of the Machine `name` on this board: the one that the human has chosen, or one by the
/// names of the Machines. That one does not depend on what is chosen for others, so that nobody has
/// to get used to a new one because of them.
pub(super) fn machine_color(view: &BoardView, name: &str) -> Color {
    color_with(view, name, view.machine_colors.get(name).copied())
}

/// The colour that the Machine `name` has on this board if the human chooses this one for it.
pub(super) fn color_with(view: &BoardView, name: &str, chosen: Option<MachineColor>) -> Color {
    if let Some(color) = chosen.and_then(chosen_machine_color) {
        return color;
    }
    let colors = machine_colors();
    let names = view.machines.iter().map(String::as_str);
    colors[color_of(name, names, colors.len())]
}

/// Which of the `colors` a name has among `names`, which are in alphabetical order.
///
/// It depends on nothing but the names, so that it is the same after every start. Another
/// name leaves most of them as they are, and none is used twice while there are enough.
fn color_of<'a>(name: &str, names: impl Iterator<Item = &'a str>, colors: usize) -> usize {
    let mut is_taken = vec![false; colors];
    for other in names {
        let first = (hash(other) % colors as u64) as usize;
        let mut free = (first..colors).chain(0..first);
        let color = free.find(|color| !is_taken[*color]).unwrap_or(first);
        if other == name {
            return color;
        }
        is_taken[color] = true;
    }
    (hash(name) % colors as u64) as usize
}

/// FNV-1a. That of the standard library may change with its version.
fn hash(name: &str) -> u64 {
    name.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The name of a Machine and, with a connection to the Hub, where it is.
pub(super) fn machine_state(view: &BoardView, name: &str) -> String {
    let shown = view.display_name(name);
    match presence_label(view, name) {
        Some(presence) => format!("{shown} · {presence}"),
        None => shown.to_string(),
    }
}

/// The same for the details: an alias, and the real name next to it for the commands.
pub(super) fn machine_detail_state(view: &BoardView, name: &str) -> String {
    let shown = view.display_name_with_name(name);
    match presence_label(view, name) {
        Some(presence) => format!("{shown} · {presence}"),
        None => shown,
    }
}

/// What the card of `item` says about its Machine `name`: only what is wrong with the
/// assignment, that its agent is being started there, or that the Machine is Offline while the
/// item is being worked on there.
pub(super) fn machine_on_card(view: &BoardView, item: &Item, name: &str) -> String {
    let is_starting = view.starting_elsewhere(item).is_some();
    let presence = view.hub.as_ref().map(|hub| hub.presence(name, view.now));
    // Until this computer has seen it offline long enough, the Hub itself may have been away.
    let is_absent = view
        .hub
        .as_ref()
        .is_some_and(|hub| hub.absent_since(name).is_some());
    let is_wrong = match presence {
        Some(Presence::NotRegistered) => true,
        Some(Presence::Offline(_)) => is_absent && (item.is_being_worked_on() || is_starting),
        _ => false,
    };
    let machine = if is_wrong {
        machine_state(view, name)
    } else {
        view.display_name(name).to_string()
    };
    if is_starting {
        format!("{machine} · {}", tr("starting"))
    } else {
        machine
    }
}

/// The same for one that waits in the Start Queue, which chooses its Machine: the one that it
/// would choose now, or has chosen. `None` if that is not up to the queue.
pub(super) fn chosen_on_card(view: &BoardView, queued: &QueuedStart) -> Option<(String, Color)> {
    let choice = queued.choice.as_ref()?;
    Some(match &choice.now {
        Some(name) => {
            let shown = view.display_name(name);
            let text = if queued.is_starting() {
                shown.to_string()
            } else {
                fill("any → {}", &[shown])
            };
            (text, machine_color(view, name))
        }
        None => (tr("any machine").to_string(), gray()),
    })
}

/// The Machines that have been Offline for so long that the Facilitator tells the human,
/// with the items there and those that wait for it. The board says so for as long as that is the case.
pub(super) fn offline_machines(view: &BoardView) -> String {
    let Some(hub) = &view.hub else {
        return String::new();
    };
    let (work, waiting) = (&view.work_by_machine, &view.queued_by_machine);
    let offline = offline_work(work, waiting, hub, view.now);
    // Until this computer has seen it offline long enough, the Hub itself may have been away.
    let offline = offline.filter(|offline| hub.absent_since(offline.machine).is_some());
    let offline = offline.filter(OfflineWork::is_too_long).map(|offline| {
        let lasted = lasted_label(Lasted::of(offline.lasted));
        let keys = [offline.keys, offline.waiting].concat().join(", ");
        let shown = view.display_name(offline.machine);
        fill("{} offline {}: {}", &[shown, &lasted, &keys])
    });
    offline.collect::<Vec<_>>().join(" · ")
}

fn presence_label(view: &BoardView, name: &str) -> Option<String> {
    let presence = view.hub.as_ref()?.presence(name, view.now);
    Some(match presence {
        Presence::Here => tr("this computer").to_string(),
        Presence::Online => tr("online").to_string(),
        Presence::Offline(lasted) => {
            let lasted = lasted_label(Lasted::since_contact(lasted));
            fill("offline {}", &[lasted])
        }
        Presence::NeverConnected => tr("not connected yet").to_string(),
        Presence::Unknown => tr("unknown").to_string(),
        Presence::NotRegistered => tr("not registered").to_string(),
    })
}

/// The same for the list, which also says of a Machine that is online if it is
/// [late](HubLink::late_since).
fn listed_label(view: &BoardView, name: &str) -> Option<String> {
    let is_late = |hub: &HubLink| hub.late_since(name, view.now).is_some();
    if view.hub.as_ref().is_some_and(is_late) {
        return Some(tr("online, up to 1m late").to_string());
    }
    presence_label(view, name)
}

/// What the human wants of the Machine other than of all: its priority, written as that of an
/// item is on the board, how hard its items may be, and that it gets no new ones.
fn settings_label(picker: &MachinePicker, name: &str) -> Option<String> {
    let settings = picker.settings.get(name)?;
    let priority = settings
        .own_priority()
        .map(|priority| format!("P{priority}"));
    let excluded = (!settings.assign).then(|| tr("no new items").to_string());
    let limit = settings.max_difficulty;
    let limit = limit.map(|limit| fill("up to {}", &[tr(limit.as_str())]));
    let labels: Vec<String> = priority.into_iter().chain(limit).chain(excluded).collect();
    (!labels.is_empty()).then(|| labels.join(" · "))
}

/// Since when the Machine is away, and whether it finishes what it has.
fn away_label(view: &BoardView, name: &str) -> Option<String> {
    let away = view.hub.as_ref()?.away(name)?;
    let since = clock(away.since, view.now);
    let text = if away.keep {
        "away since {}, finishes its items"
    } else {
        "away since {}"
    };
    Some(fill(text, &[since]))
}

/// Since when the Machine is online again without the queue choosing it yet.
fn settling_since(view: &BoardView, picker: &MachinePicker, name: &str) -> Option<Timestamp> {
    let settings = picker.settings.get(name)?;
    service::settling_since(view.hub.as_ref()?, settings, name, view.now)
}

/// How long this computer has not reached the Hub, as the list says it: in seconds during
/// the first minute, as the header does.
fn no_contact_note(now: Timestamp, at: Timestamp) -> String {
    let lasted = lasted_label(Lasted::since_contact(now.duration_since(at)));
    let text = "no contact with the hub for {}; `herdr-scrum hub status` says why";
    fill(text, &[lasted])
}

/// What there is to say below the names, and in which colour.
fn note(view: &BoardView, picker: &MachinePicker) -> (String, Color) {
    let lost = view.hub.as_ref().filter(|hub| !hub.is_current(view.now));
    if let Some(at) = lost.and_then(|hub| hub.listed_at) {
        return (no_contact_note(view.now, at), yellow());
    }
    let rule = if picker.only_known {
        "only machines that are registered with the hub; `herdr-scrum hub invite NAME` adds one"
    } else {
        "a name has 1 to 32 lowercase letters, digits or hyphens"
    };
    let color = if picker.is_refused() {
        red()
    } else {
        muted_text()
    };
    (tr(rule).to_string(), color)
}

pub(super) fn draw_machines(
    frame: &mut Frame,
    view: &BoardView,
    picker: &MachinePicker,
    asks: bool,
    area: Rect,
) {
    const WIDTH: u16 = 60;

    let width = usize::from(WIDTH.min(area.width).saturating_sub(2));
    let (rule, color) = note(view, picker);
    let mut rules = vec![Line::styled(rule, Style::default().fg(color))];
    let names = picker.known.iter().map(String::as_str);
    let settling = names.filter(|name| settling_since(view, picker, name).is_some());
    let settling: Vec<&str> = settling.map(|name| view.display_name(name)).collect();
    if !settling.is_empty() {
        let text = "the queue chooses {} again after 5 minutes online";
        let text = fill(text, &[settling.join(", ")]);
        rules.push(Line::styled(text, Style::default().fg(yellow())));
    }
    for (name, trouble) in &picker.branches {
        if let Some(report) = not_followed_report(&trouble.place, name, &trouble.branch) {
            let text = translate_in(view, &report);
            rules.push(Line::styled(text, Style::default().fg(yellow())));
        }
    }
    let rule = wrapped(rules, width);
    // All names count, so that the popup keeps its size while one is typed. One row is for
    // a new name, or for none, and one for the buttons.
    let height = u16::try_from(picker.known.len() + 2 + rule.len() + 3).unwrap_or(u16::MAX);
    let popup = centered_rect_fixed(WIDTH, height.min(area.height), area);
    clear_popup(frame, popup);

    let title = match &picker.item_keys[..] {
        [key] => fill("Assign {} to a machine", &[key]),
        keys => fill(
            "Assign {} marked item(s) to a machine",
            &[&keys.len().to_string()],
        ),
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {title} "))
        .title_bottom(discard_question(asks));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    let rule_rows = u16::try_from(rule.len()).unwrap_or(u16::MAX);
    let [input, list, below, buttons] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(rule_rows),
        Constraint::Length(1),
    ])
    .areas(inner);
    let text = fill("name: {}_", &[&picker.input]);
    frame.render_widget(Paragraph::new(text), input);
    frame.render_widget(Paragraph::new(rule), below);

    let choices = picker.choices();
    let rows = choices.iter().enumerate().map(|(row, choice)| {
        let is_selected = row == picker.selected;
        let style = selected_text(is_selected);
        let cursor = Span::styled(if is_selected { "▸ " } else { "  " }, style);
        let named = |name: &str| {
            let style = style.fg(machine_color(view, name));
            let shown = Span::styled(
                format!("{}{}", MACHINE.symbol, view.display_name(name)),
                style,
            );
            let real = view
                .machine_alias(name)
                .map(|_| Span::styled(format!(" ({name})"), style.fg(muted_text())));
            (shown, real)
        };
        let mut line = Line::from(cursor);
        match choice {
            MachineChoice::Known(name) => {
                let (shown, real) = named(name);
                line.push_span(shown);
                if let Some(real) = real {
                    line.push_span(real);
                }
                if let Some(presence) = listed_label(view, name) {
                    let presence = format!("  {presence}");
                    line.push_span(Span::styled(presence, style.fg(muted_text())));
                }
                if let Some(settings) = settings_label(picker, name) {
                    let settings = format!("  {settings}");
                    line.push_span(Span::styled(settings, style.fg(yellow())));
                }
                if let Some(away) = away_label(view, name) {
                    line.push_span(Span::styled(format!("  {away}"), style.fg(yellow())));
                }
                if let Some(since) = settling_since(view, picker, name) {
                    let back = fill("back since {}", &[clock(since, view.now)]);
                    line.push_span(Span::styled(format!("  {back}"), style.fg(yellow())));
                }
                if let Some(trouble) = picker.branches.get(*name) {
                    let branch = trouble
                        .place
                        .not_followed
                        .as_ref()
                        .map_or(trouble.branch.as_str(), |it| it.branch.as_str());
                    let behind = fill("{} does not follow", &[branch]);
                    line.push_span(Span::styled(format!("  {behind}"), style.fg(yellow())));
                }
                if picker.current.contains(*name) {
                    let now = format!("  {}", tr("(now)"));
                    line.push_span(Span::styled(now, style.fg(muted_text())));
                }
            }
            MachineChoice::New(name) => {
                line.push_span(Span::styled(format!("{} ", tr("new:")), style));
                line.push_span(named(name).0);
            }
            MachineChoice::Nobody => {
                line.push_span(Span::styled(tr("cancel the assignment"), style));
            }
        }
        ListItem::new(line)
    });
    let selected = Some(picker.selected);
    draw_popup_list(
        frame,
        view,
        Modal::Machines,
        Block::default(),
        rows.collect(),
        selected,
        list,
    );
    draw_machine_buttons(frame, view, buttons);
}

/// What a finger needs below the list, where there is no keyboard: the form for how the Machine is
/// shown, and the way out.
fn draw_machine_buttons(frame: &mut Frame, view: &BoardView, area: Rect) {
    let button = |label, code, modifiers| Button {
        target: Target::Key(code, modifiers),
        label: tr(label),
        style: Style::default(),
    };
    let control = KeyModifiers::CONTROL;
    let look = button("[ Alias and colour ]", KeyCode::Char('e'), control);
    let close = button("[ Close ]", KeyCode::Esc, KeyModifiers::NONE);
    draw_buttons(frame, view, &[look, close], area);
}

/// Ask whether an item is to be taken back, and say what that comes to.
pub(super) fn draw_take_back(
    frame: &mut Frame,
    view: &BoardView,
    dialog: &TakeBackDialog,
    area: Rect,
) {
    let width = area.width.saturating_sub(4).min(72);
    let inner_width = usize::from(width.saturating_sub(2));
    let key = &dialog.item_key;
    let mut lines = Vec::new();
    match &dialog.there {
        Some(there) => {
            let shown = view.display_name(&there.machine);
            let question = fill("Take back {} from {}?", &[key.as_str(), shown]);
            lines.push(Line::styled(
                question,
                Style::default().fg(yellow()).add_modifier(Modifier::BOLD),
            ));
            let lasted = |time| lasted_label(Lasted::since_contact(time));
            let local = |at| clock(at, Timestamp::now());
            for point in there.consequences(lasted, local) {
                lines.push(Line::from(""));
                lines.push(Line::from(translate_in(view, &point)));
            }
        }
        None => lines.push(Line::from(fill(
            "{} is not at another machine any more.",
            &[key],
        ))),
    }
    let lines = wrapped(lines, inner_width);
    let answers = Answers::of(view, Modal::TakeBack, width);
    // With a blank line above the buttons.
    let height = u16::try_from(lines.len() + 3).unwrap_or(u16::MAX);
    let height = height.saturating_add(answers.rows_inside());
    let popup = centered_rect_fixed(width, height.min(area.height), area);
    clear_popup(frame, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {} ", tr("Take back")));
    frame.render_widget(Paragraph::new(lines).block(block), popup);
    answers.draw(frame, view, popup, area);
}

/// Ask whether a Machine is to be sent away, and list the items that this is about. Returns
/// whether there is more text than room.
pub(super) fn draw_away(
    frame: &mut Frame,
    view: &BoardView,
    dialog: &AwayDialog,
    area: Rect,
) -> bool {
    let width = area.width.saturating_sub(4).min(72);
    let inner_width = usize::from(width.saturating_sub(2));
    let plan = &dialog.plan;
    let shown = view.display_name(&plan.machine);
    let question = fill("Send {} away?", &[shown]);
    let bold = Style::default().fg(yellow()).add_modifier(Modifier::BOLD);
    let mut lines = vec![Line::styled(question, bold)];
    for (text, items) in plan.groups(false, |at| clock(at, Timestamp::now())) {
        lines.extend([Line::from(""), Line::from(translate_in(view, &text))]);
        let items = items.iter().map(translate);
        lines.extend(items.map(|item| Line::from(format!("- {item}"))));
    }
    for text in plan.rest(false) {
        lines.extend([Line::from(""), Line::from(translate_in(view, &text))]);
    }
    let lines = wrapped(lines, inner_width);
    let answers = Answers::of(view, Modal::Away, width);
    let height = u16::try_from(lines.len() + 2).unwrap_or(u16::MAX);
    let height = height.saturating_add(answers.rows_inside());
    let popup = centered_rect_fixed(width, height.min(area.height), area);
    clear_popup(frame, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded);
    let inner = answers.above(block.inner(popup));
    let max_scroll = max_scroll(&lines, inner.height);
    let offset = keep_in_range(&dialog.scroll, max_scroll);
    let position = scroll_position(offset, max_scroll);
    let block = block.title(format!(" {}{position} ", tr("Take a machine out")));
    frame.render_widget(block, popup);
    frame.render_widget(Paragraph::new(lines).scroll((offset, 0)), inner);
    answers.draw(frame, view, popup, area);
    max_scroll > 0
}

#[cfg(test)]
mod tests {
    use super::*;

    use jiff::{SignedDuration, Timestamp};

    use crate::domain::{Absence, Status};
    use crate::service::take_back::TakeBack;
    use crate::tui::app::{ItemDetailView, PlannerPreview};
    use crate::tui::ui::i18n::{Locale, TEST_LOCALE};
    use crate::tui::ui::test_support::*;
    use crate::tui::ui::{draw, in_chinese};

    fn now() -> Timestamp {
        "2026-12-28T12:00:00Z".parse().expect("a time")
    }

    /// An item that is assigned to `name`, with the list of the Machines on it.
    fn picking(name: &str, hub: Option<HubLink>) -> BoardView {
        let mut view = sample_view();
        view.items[0].machine = Some(name.to_string());
        view.machines = [name.to_string()].into();
        view.now = now();
        let known = ["air", "mini", "studio", "vps"].map(str::to_string);
        let picker = MachinePicker::new(
            vec!["S-1".to_string()],
            known.into(),
            [name.to_string()].into(),
        );
        view.machine_picker = Some(MachinePicker {
            only_known: hub.is_some(),
            ..picker
        });
        view.hub = hub;
        view
    }

    /// What is inside the frame of the list, without the input and the buttons below.
    fn list(view: &BoardView) -> Vec<String> {
        let cells = screen_cells(120, 30, |frame| draw(frame, view));
        // The popup is 60 columns wide and in the middle.
        let rows = cells.iter().map(|row| row[30..90].concat());
        let rows = rows.skip_while(|row| !row.starts_with("╭ Assign"));
        let rows = rows.skip(2).take_while(|row| !row.starts_with('╰'));
        let rows = rows.map(|row| row.trim_matches(['│', ' ']).to_string());
        let mut rows: Vec<String> = rows.collect();
        let buttons = rows.pop();
        assert_eq!(buttons.as_deref(), Some("[ Alias and colour ]  [ Close ]"));
        rows
    }

    #[test]
    fn the_list_says_where_each_machine_is() {
        let connected = |change: fn(&mut HubLink)| {
            let mut link = HubLink::sample(now());
            change(&mut link);
            picking("air", Some(link))
        };
        let rule = [
            "only machines that are registered with the hub;",
            "`herdr-scrum hub invite NAME` adds one",
        ];
        assert_eq!(
            list(&connected(|_| {})),
            [
                "▸ ▣ air  online  (now)",
                "▣ mini  this computer",
                "▣ studio  offline 12m",
                "▣ vps  not connected yet",
                "cancel the assignment",
                rule[0],
                rule[1],
            ]
        );
        // The Hub was not reached for two hours, so nobody knows who is there now.
        let lost = connected(|link| link.listed_at = Some(now() - SignedDuration::from_hours(2)));
        assert_eq!(
            list(&lost),
            [
                "▸ ▣ air  unknown  (now)",
                "▣ mini  this computer",
                "▣ studio  unknown",
                "▣ vps  not connected yet",
                "cancel the assignment",
                "no contact with the hub for 2h; `herdr-scrum hub status`",
                "says why",
            ]
        );
        // The note counts the first minute in seconds, as the header does.
        let fresh = connected(|link| link.listed_at = Some(now() - SignedDuration::from_secs(12)));
        let lines = list(&fresh);
        assert!(lines.iter().all(|line| !line.contains("0m")), "{lines:?}");
        let cells = in_chinese(|| screen_cells(120, 30, |frame| draw(frame, &fresh)));
        let screen: String = cells.iter().flatten().map(String::as_str).collect();
        assert!(!screen.contains("0分钟"), "{screen}");
        let at = now() - SignedDuration::from_secs(12);
        let english = no_contact_note(now(), at);
        assert!(
            english.starts_with("no contact with the hub for 12s;"),
            "{english}"
        );
        let chinese = in_chinese(|| no_contact_note(now(), at));
        assert!(chinese.contains("已经 12秒 没有连上同步服务"), "{chinese}");
        assert_eq!(
            list(&picking("air", None)),
            [
                "▸ ▣ air  (now)",
                "▣ mini",
                "▣ studio",
                "▣ vps",
                "cancel the assignment",
                "a name has 1 to 32 lowercase letters, digits or hyphens",
            ],
            "without a hub as ever"
        );
    }

    #[test]
    fn the_list_shows_the_alias_with_the_real_name_beside_it() {
        let mut view = picking("air", Some(HubLink::sample(now())));
        view.machine_aliases
            .insert("mini".to_string(), "M6 主机".to_string());
        let config: crate::config::Config =
            toml::from_str("[machines.mini]\nalias = \"M6 主机\"\n").expect("config");
        view.machine_picker.as_mut().expect("the list").settings = config.machines;
        assert_eq!(
            list(&view)[..4],
            [
                "▸ ▣ air  online  (now)",
                "▣ M6 主机 (mini)  this computer",
                "▣ studio  offline 12m",
                "▣ vps  not connected yet",
            ]
        );
        let buffer = frame_buffer(Rect::new(0, 0, 120, 30), |frame| draw(frame, &view));
        let row = (0..buffer.area.height)
            .find(|y| {
                (0..buffer.area.width.saturating_sub(1))
                    .any(|x| buffer[(x, *y)].symbol() == "M" && buffer[(x + 1, *y)].symbol() == "6")
            })
            .expect("the machine row");
        let at = |symbol: &str| {
            (0..buffer.area.width)
                .find(|x| buffer[(*x, row)].symbol() == symbol)
                .unwrap_or_else(|| panic!("no {symbol} in row {row}"))
        };
        let alias = at("M");
        let real = at("(");
        assert_eq!(
            buffer[(alias, row)].fg,
            machine_color(&view, "mini"),
            "the alias has the colour of the machine"
        );
        assert_eq!(
            buffer[(real, row)].fg,
            muted_text(),
            "the real name is in the secondary colour"
        );
    }

    #[test]
    fn the_list_says_what_the_human_wants_of_a_machine() {
        let settings = "[machines.air]\npriority = 1\n[machines.mini]\npriority = 3\n\
                        max_difficulty = \"medium\"\n\
                        [machines.studio]\nassign = false\n\
                        [machines.vps]\npriority = 5\nmax_difficulty = \"easy\"\nassign = false\n";
        let config: crate::config::Config = toml::from_str(settings).expect("config");
        let mut view = picking("air", Some(HubLink::sample(now())));
        let picker = view.machine_picker.as_mut().expect("the list");
        picker.settings = config.machines;
        assert_eq!(
            list(&view)[..4],
            [
                "▸ ▣ air  online  P1  (now)",
                "▣ mini  this computer  up to medium",
                "▣ studio  offline 12m  no new items",
                "▣ vps  not connected yet  P5 · up to easy · no new items",
            ]
        );
        let cells = in_chinese(|| screen_cells(120, 30, |frame| draw(frame, &view)));
        let screen: String = cells.iter().flatten().map(String::as_str).collect();
        let screen = screen.replace(' ', "");
        assert!(screen.contains("▣mini这台电脑难度上限：中等"), "{screen}");
        assert!(screen.contains("▣studio离线12分钟不分配"), "{screen}");
    }

    /// It is online, so the human would wonder why it gets nothing.
    #[test]
    fn the_list_says_that_a_machine_has_only_just_come_back() {
        let mut link = HubLink::sample(now());
        let ago = |minutes| now() - SignedDuration::from_mins(minutes);
        link.machines[0].absence = Some(Absence {
            since: ago(40),
            noticed_at: ago(39),
            back_since: Some(ago(2)),
        });
        let mut view = picking("air", Some(link));
        let line = |view: &BoardView| {
            let list = list(view);
            (list[0].clone(), list.last().expect("a line").clone())
        };
        assert_eq!(line(&view).0, "▸ ▣ air  online  (now)", "it is chosen");
        let picker = view.machine_picker.as_mut().expect("the list");
        let config = "[machines.air]\nhand_over_after_mins = 20\n";
        let config: crate::config::Config = toml::from_str(config).expect("config");
        picker.settings = config.machines;
        let since = clock(ago(2), now());
        let (air, below) = line(&view);
        assert_eq!(air, format!("▸ ▣ air  online  back since {since}  (now)"));
        assert_eq!(below, "the queue chooses air again after 5 minutes online");
        let cells = in_chinese(|| screen_cells(120, 30, |frame| draw(frame, &view)));
        let screen: String = cells.iter().flatten().map(String::as_str).collect();
        let screen = screen.replace(' ', "");
        assert!(screen.contains("起恢复联网"), "{screen}");
        assert!(
            screen.contains("air连续在线满5分钟以后，队列才会再选它"),
            "{screen}"
        );
    }

    /// `air` is online, and has had no live connection for so many seconds.
    fn without_live(seconds: i64) -> BoardView {
        let mut link = HubLink::sample(now());
        link.machines[0].without_live_since = Some(now() - SignedDuration::from_secs(seconds));
        picking("air", Some(link))
    }

    #[test]
    fn the_list_says_which_machine_is_late() {
        let first = |view: &BoardView| list(view).swap_remove(0);
        assert_eq!(first(&without_live(119)), "▸ ▣ air  online  (now)");
        let late = without_live(120);
        assert_eq!(first(&late), "▸ ▣ air  online, up to 1m late  (now)");
        assert_eq!(list(&late)[1], "▣ mini  this computer");
        TEST_LOCALE.set(Some(Locale::Zh));
        let cells = screen_cells(120, 30, |frame| draw(frame, &late));
        TEST_LOCALE.set(None);
        let screen: String = cells.concat().concat();
        assert!(screen.contains("air  在线，最多晚一分钟"), "{screen}");
    }

    #[test]
    fn the_list_says_why_the_base_branch_of_a_machine_did_not_follow() {
        let mut view = picking("air", Some(HubLink::sample(now())));
        let place = crate::service::base_branches::Place {
            state: crate::service::base_branches::PlaceState::Behind(2),
            has_arrived: true,
            behind: Some(2),
            not_followed: Some(crate::domain::NotFollowed {
                branch: "main".to_string(),
                code: "uncommitted_changes".to_string(),
                reason: "/srv/demo has uncommitted changes".to_string(),
            }),
            problem: None,
        };
        view.machine_picker
            .as_mut()
            .expect("the list")
            .branches
            .insert(
                "air".to_string(),
                crate::tui::app::MachineBranch {
                    branch: "main".to_string(),
                    place,
                },
            );
        assert_eq!(
            list(&view)[0],
            "▸ ▣ air  online  main does not follow  (now)"
        );
        let screen = list(&view).join(" ");
        let screen = screen.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            screen.contains(
                "main on air: 2 commits behind; the checkout has uncommitted changes: \
                 /srv/demo has uncommitted changes; commit, stash or undo them on air"
            ),
            "{screen}"
        );

        TEST_LOCALE.set(Some(Locale::Zh));
        let cells = screen_cells(120, 30, |frame| draw(frame, &view));
        TEST_LOCALE.set(None);
        let rows = cells.iter().map(|row| row[30..90].concat());
        let rows = rows.skip_while(|row| !row.starts_with('╭')).skip(2);
        let rows: Vec<String> = rows
            .take_while(|row| !row.starts_with('╰'))
            .map(|row| row.trim_matches(['│', ' ']).to_string())
            .collect();
        let screen = rows.join(" ");
        let compact = screen.replace(' ', "");
        for says in [
            "main没有跟上",
            "main在air上：落后2个提交",
            "那台机器上的检出有未提交的改动",
            "/srv/demohasuncommittedchanges",
            "请在air上提交、贮藏或撤销这些改动",
        ] {
            assert!(compact.contains(says), "no {says:?} in {screen}");
        }
    }

    #[test]
    fn a_reason_of_more_than_one_line_stays_on_one_line_in_the_list() {
        let view_with = |reason: &str| {
            let mut view = picking("air", Some(HubLink::sample(now())));
            let place = crate::service::base_branches::Place {
                state: crate::service::base_branches::PlaceState::Behind(1),
                has_arrived: true,
                behind: Some(1),
                not_followed: Some(crate::domain::NotFollowed {
                    branch: "main".to_string(),
                    code: "write_failed".to_string(),
                    reason: reason.to_string(),
                }),
                problem: None,
            };
            view.machine_picker
                .as_mut()
                .expect("the list")
                .branches
                .insert(
                    "air".to_string(),
                    crate::tui::app::MachineBranch {
                        branch: "main".to_string(),
                        place,
                    },
                );
            view
        };
        let multiline = view_with("error: first line\nfatal: second line");
        let single_line = view_with("error: first line fatal: second line");
        assert_eq!(list(&multiline), list(&single_line));
        let screen = list(&multiline).join(" ");
        let screen = screen.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            screen.contains("error: first line fatal: second line"),
            "{screen}"
        );
    }

    /// How it is about work that nobody has begun there, or that is over.
    #[test]
    fn a_card_only_says_that_its_machine_is_not_registered() {
        let link = Some(HubLink::sample(now()));
        for (hub, name, card, details) in [
            (&link, "studio", "studio", "studio · offline 12m"),
            (&link, "mini", "mini", "mini · this computer"),
            (&link, "old", "old · not registered", "old · not registered"),
            (&None, "old", "old", "old"),
        ] {
            let view = picking(name, hub.clone());
            assert!(!view.items[0].is_being_worked_on());
            assert_eq!(machine_on_card(&view, &view.items[0], name), card);
            assert_eq!(machine_state(&view, name), details);
        }
        let view = picking("old", link);
        TEST_LOCALE.set(Some(Locale::Zh));
        let texts = ["air", "studio", "vps", "mini", "old"].map(|name| machine_state(&view, name));
        TEST_LOCALE.set(None);
        assert_eq!(
            texts,
            [
                "air · 在线",
                "studio · 离线 12分钟",
                "vps · 还没有连接过",
                "mini · 这台电脑",
                "old · 没有登记"
            ]
        );
    }

    /// All that the question about S-1 says, without its frame and line breaks.
    fn question(there: Option<TakeBack>, locale: Locale) -> String {
        let mut view = sample_view();
        let there = |item| there.map(|there| TakeBack { item, ..there });
        view.take_back = Some(TakeBackDialog {
            item_key: "S-1".to_string(),
            there: there(view.items[0].clone()),
        });
        TEST_LOCALE.set(Some(locale));
        let cells = screen_cells(120, 40, |frame| draw(frame, &view));
        TEST_LOCALE.set(None);
        // The popup is 72 columns wide and in the middle.
        let rows = cells.iter().map(|row| row[24..96].concat());
        let rows = rows.skip_while(|row| !row.starts_with('╭')).skip(1);
        let rows = rows.take_while(|row| !row.starts_with('╰'));
        let rows: Vec<String> = rows
            .map(|row| row.trim_matches(['│', ' ']).to_string())
            .filter(|row| !row.is_empty())
            .collect();
        rows.join(if locale == Locale::Zh { "" } else { " " })
    }

    #[test]
    fn the_question_says_where_the_machine_is_and_where_the_commits_stay() {
        let there = |presence, has_reported| {
            let item = sample_view().items.remove(0);
            Some(TakeBack::sample(item, presence, has_reported))
        };
        let offline = Presence::Offline(SignedDuration::from_mins(12));
        for (there, locale, parts) in [
            (
                there(Presence::Online, false),
                Locale::En,
                [
                    "Take back S-1 from mini?",
                    "mini is online, and the agent there",
                    "That also stays there, on the branch scrum/demo/s-1.",
                ],
            ),
            (
                there(offline, true),
                Locale::En,
                [
                    "mini has been offline for 12m.",
                    "Once mini hears of this, it stops the agent.",
                    "What is missing here stays on mini, on the branch scrum/demo/s-1.",
                ],
            ),
            (
                there(Presence::Online, false),
                Locale::Zh,
                [
                    "收回 S-1（现在在 mini 上）？",
                    "mini 在线",
                    "会请 mini 把这里还缺的送来；那些也留在那里的分支",
                ],
            ),
            (
                there(offline, true),
                Locale::Zh,
                [
                    "mini 已离线 12分钟",
                    "停下 Agent",
                    "这里还缺的留在 mini 的分支 scrum/demo/s-1 上",
                ],
            ),
        ] {
            let text = question(there, locale);
            for part in parts {
                assert!(text.contains(part), "no {part:?} in {text}");
            }
        }
        let over = question(None, Locale::En);
        assert_eq!(over, "S-1 is not at another machine any more.");
    }

    /// Under a minute, the question counts in seconds, as the header does, instead of `0m`.
    #[test]
    fn a_machine_offline_for_a_moment_is_not_said_to_be_offline_for_no_time() {
        let there = |seconds| {
            let item = sample_view().items.remove(0);
            let offline = Presence::Offline(SignedDuration::from_secs(seconds));
            Some(TakeBack::sample(item, offline, false))
        };
        let english = question(there(12), Locale::En);
        assert!(
            english.contains("mini has been offline for 12s."),
            "{english}"
        );
        assert!(!english.contains("offline for 0m"), "{english}");
        let chinese = question(there(12), Locale::Zh);
        assert!(chinese.contains("mini 已离线 12秒"), "{chinese}");
        assert!(!chinese.contains("0分钟"), "{chinese}");
        let just_now = question(there(0), Locale::Zh);
        assert!(just_now.contains("mini 已离线 0秒"), "{just_now}");
    }

    #[test]
    fn the_board_is_drawn_again_when_a_machine_goes_offline_or_stays_so() {
        let mut view = picking("air", Some(HubLink::sample(now())));
        let mut after = |seconds| view.advance_to(now() + SignedDuration::from_secs(seconds));
        assert!(!after(59));
        assert!(after(60), "offline for 13 minutes");
        assert!(after(120));
        assert!(!after(150));
        assert!(after(151), "the list is old");
        assert!(!after(3600));

        let mut view = without_live(100);
        view.hub.as_mut().expect("a hub").machines.truncate(1);
        assert!(!view.advance_to(now() + SignedDuration::from_secs(19)));
        assert!(view.advance_to(now() + SignedDuration::from_secs(20)));

        let mut view = picking("air", None);
        assert!(!view.advance_to(now() + SignedDuration::from_hours(1)));
    }

    /// The list that the Hub sends `at` after it was back at `back`: only `studio` may have
    /// reported since, with `studio_seen`, and the others are still where the Hub last saw them.
    fn after_recovery(
        hub: &HubLink,
        at: Timestamp,
        gone: Timestamp,
        studio_seen: Option<Timestamp>,
    ) -> HubLink {
        let mut machines = hub.machines.clone();
        for machine in &mut machines {
            machine.absence = None;
            machine.away = None;
            machine.is_live = None;
            machine.without_live_since = None;
            match machine.name.as_str() {
                "mini" => {
                    machine.online = true;
                    machine.last_seen_at = Some(at);
                }
                "studio" => {
                    machine.online = studio_seen.is_some();
                    machine.last_seen_at = Some(studio_seen.unwrap_or(gone));
                }
                _ => {
                    machine.online = false;
                    machine.last_seen_at = Some(gone);
                }
            }
        }
        HubLink {
            listed_at: Some(at),
            machines: hub.go_on(&machines, at),
            ..hub.clone()
        }
    }

    /// The Hub was down for an hour and has just come back at [`now`], when it last heard from
    /// `studio` at `gone`. `studio` is at work on S-5.
    fn after_the_hub_was_down() -> (BoardView, HubLink, Timestamp, Timestamp) {
        let back = now();
        let gone = back - SignedDuration::from_mins(60);
        let mut before = HubLink::sample(gone);
        let studio = &mut before.machines[2];
        studio.online = true;
        studio.last_seen_at = Some(gone);
        studio.absence = None;
        let hub = after_recovery(&before, back, gone, None);
        let mut view = picking("studio", Some(hub.clone()));
        view.now = back;
        view.items[0].status = Status::InProgress;
        view.work_by_machine = [("studio".to_string(), vec!["S-5".to_string()])].into();
        (view, hub, back, gone)
    }

    #[test]
    fn a_machine_that_reports_within_two_minutes_after_the_hub_was_down_is_never_offline() {
        let (mut view, mut hub, back, gone) = after_the_hub_was_down();
        let is_quiet = |view: &BoardView| {
            assert_eq!(machine_on_card(view, &view.items[0], "studio"), "studio");
            assert_eq!(offline_machines(view), "");
        };
        is_quiet(&view);

        let one = back + SignedDuration::from_mins(1);
        hub = after_recovery(&hub, one, gone, Some(one));
        view.hub = Some(hub.clone());
        view.now = one;
        assert_eq!(
            hub.presence("studio", one),
            Presence::Online,
            "it has reported"
        );
        is_quiet(&view);

        let two = back + SignedDuration::from_mins(2);
        hub = after_recovery(&hub, two, gone, Some(two));
        view.hub = Some(hub);
        view.now = two;
        is_quiet(&view);
    }

    #[test]
    fn after_the_hub_was_down_a_machine_that_stays_offline_shows_after_two_minutes() {
        let (mut view, mut hub, back, gone) = after_the_hub_was_down();
        assert_eq!(machine_on_card(&view, &view.items[0], "studio"), "studio");
        assert_eq!(offline_machines(&view), "");
        assert_eq!(
            listed_label(&view, "studio"),
            Some("offline 1h".to_string()),
            "the list of machines still says what the Hub says"
        );

        let one = back + SignedDuration::from_mins(1);
        hub = after_recovery(&hub, one, gone, None);
        view.hub = Some(hub.clone());
        view.now = one;
        assert_eq!(machine_on_card(&view, &view.items[0], "studio"), "studio");
        assert_eq!(offline_machines(&view), "");

        let two = back + SignedDuration::from_mins(2);
        hub = after_recovery(&hub, two, gone, None);
        view.hub = Some(hub);
        view.now = two;
        // It has been offline for 62 minutes: since the Hub last heard from it, not since it
        // came back.
        assert_eq!(
            machine_on_card(&view, &view.items[0], "studio"),
            "studio · offline 1h"
        );
        assert_eq!(offline_machines(&view), "studio offline 1h: S-5");
    }

    fn colors_of(names: &[&str]) -> Vec<usize> {
        let color = |name: &&str| color_of(name, names.iter().copied(), 6);
        names.iter().map(color).collect()
    }

    #[test]
    fn no_two_machines_have_the_same_color_while_there_are_enough() {
        let names = ["air", "builder", "m4-pro", "mini", "studio", "vps", "work"];
        for few in 1..=6 {
            for names in names.windows(few) {
                let mut colors = colors_of(names);
                assert_eq!(colors, colors_of(names), "the same names, the same colours");
                colors.sort_unstable();
                colors.dedup();
                assert_eq!(colors.len(), few, "{names:?}");
            }
        }
        // With more of them, each still has one.
        assert!(colors_of(&names).iter().all(|color| *color < 6));
        // So has one that the board does not know yet.
        assert!(color_of("new", ["mini"].into_iter(), 6) < 6);
    }

    /// The colours in which `text` is on the screen, each time that it is there.
    fn colors_of_text(view: &BoardView, text: &str) -> Vec<Color> {
        let buffer = frame_buffer(Rect::new(0, 0, 140, 40), |frame| draw(frame, view));
        let rows = buffer.content().chunks(140);
        let found = rows.flat_map(|row| {
            let starts = (0..row.len()).filter(|start| {
                let cells = row[*start..].iter().map(|cell| cell.symbol());
                cells.take(text.chars().count()).collect::<String>() == text
            });
            starts.map(|start| row[start].fg).collect::<Vec<_>>()
        });
        found.collect()
    }

    #[test]
    fn a_chosen_color_is_everywhere_where_the_machine_has_one() {
        const CHOSEN: &str = "#12abef";
        let chosen = chosen_machine_color(CHOSEN.parse().expect("a color"));
        let chosen = chosen.expect("the theme shows any");
        let list_with = |change: fn(&mut BoardView)| {
            let mut view = picking("mini", None);
            view.selected_col = 1;
            let color = CHOSEN.parse().expect("a color");
            view.machine_colors = [("mini".to_string(), color)].into();
            change(&mut view);
            view
        };
        let with = |change: fn(&mut BoardView)| {
            let mut view = list_with(change);
            view.machine_picker = None;
            view
        };
        let list = list_with(|_| ());
        let card = with(|_| ());
        let details = with(|view| view.show_details = true);
        let popup = with(|view| {
            view.item_detail = Some(ItemDetailView {
                item: view.items[0].clone(),
                events: Vec::new(),
                scroll: Default::default(),
            });
        });
        let plan = with(|view| {
            view.planner_open = true;
            view.planner_preview = Some(PlannerPreview {
                plan: crate::service::parse_plan(
                    r#"{"items":[{"title":"One","machine":"mini"}]}"#,
                    14,
                )
                .expect("plan"),
                warnings: Vec::new(),
                scroll: Default::default(),
            });
        });
        let queue = with(|view| {
            view.items[0].machine = None;
            let queued = queued_anywhere("mini", queued_start(1, &[], 0));
            view.queued_starts.insert(1, queued);
        });
        for (place, view, text, times) in [
            ("the card", &card, "▣ mini", 1),
            ("the list", &list, "▣ mini", 1),
            ("the details", &details, "mini", 2),
            ("the popup", &popup, "mini", 1),
            ("the plan", &plan, "▣ mini", 1),
            ("the queue", &queue, "▣ any → mini", 1),
        ] {
            let found = colors_of_text(view, text);
            assert!(found.len() >= times, "{place}: {found:?}");
            assert!(found.iter().all(|it| *it == chosen), "{place}: {found:?}");
        }
        // The others in the list have their own.
        assert!(!colors_of_text(&list, "▣ air").contains(&chosen));
    }
}
