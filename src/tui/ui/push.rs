//! What is not pushed yet, in the lower border of the header, and the question whether to push it.

use std::rc::Rc;

use crossterm::event::{KeyCode, KeyModifiers};
use jiff::Timestamp;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Margin, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};

use super::dialogs::scroll_position;
use super::i18n::{fill, status_label, tr};
use super::joined::clock;
use super::theme::{accent, gray, muted_text, red, yellow};
use super::wrap::{blanks, hanging, wrapped};
use super::{active_style, centered_rect_fixed, clear_popup, keep_in_range, max_scroll};
use crate::domain::short_commit;
use crate::service::push::PushPlan;
use crate::tui::app::{BoardView, FormField, KeyAction, PushDialog, PushField, PushShows, Target};

/// A finger covers several cells, so next to a label they count as well.
const REACH: u16 = 2;

/// Such as `1 commit`.
pub fn commit_count(commits: usize) -> String {
    match commits {
        1 => tr("1 commit").to_string(),
        _ => fill("{} commits", &[commits.to_string()]),
    }
}

/// How much is not pushed, or how the last push stands, with the key for that: the longest text
/// first, and last one that is as short as possible. Empty if there is nothing to say.
pub(super) fn push_labels(view: &BoardView) -> Vec<Line<'static>> {
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let unpushed = &view.unpushed;
    let count = match unpushed.items.len() {
        0 => unpushed.commits,
        items => items,
    };
    let (texts, style) = match &view.push {
        Some(push) if push.outcome.is_none() => {
            let texts = vec![tr("pushing…").to_string(), "↑…".to_string()];
            (texts, Style::default().fg(muted_text()))
        }
        Some(_) => {
            let texts = vec![tr("push failed").to_string(), "↑!".to_string()];
            (texts, bold.fg(red()))
        }
        None if count == 0 => return Vec::new(),
        None => {
            let long = match unpushed.items.len() {
                0 => fill("{} not pushed", &[commit_count(count)]),
                // The items are what the human has accepted, and the commits are not.
                _ => fill("{} not pushed", &[item_count(count)]),
            };
            (vec![long, format!("↑{count}")], bold.fg(accent()))
        }
    };
    let key = view.keymap.key(KeyAction::Push);
    let key = key.map(|key| format!(" ({key})")).unwrap_or_default();
    let line = |text| Line::from(Span::styled(format!(" {text}{key} "), style));
    texts.into_iter().map(line).collect()
}

fn item_count(items: usize) -> String {
    match items {
        1 => tr("1 item").to_string(),
        _ => fill("{} items", &[items.to_string()]),
    }
}

/// Have a click on `label` at the right end of the header open the question. All rows of the header
/// count: nothing else there can be clicked, and a finger rarely hits a single one.
pub(super) fn add_push_target(view: &BoardView, header: Rect, label: u16) {
    let width = (label + 1 + REACH).min(header.width);
    let place = Rect {
        x: header.right() - width,
        width,
        ..header
    };
    view.targets.borrow_mut().add(place, Target::Push);
}

/// Returns whether there is more text than room.
pub(super) fn draw_push(
    frame: &mut Frame,
    view: &BoardView,
    dialog: &PushDialog,
    area: Rect,
) -> bool {
    let width = area.width.saturating_sub(4).min(76);
    let lines = lines_for(dialog, usize::from(width.saturating_sub(2)).max(1));

    // The frame, a blank line and the buttons.
    let height = u16::try_from(lines.len() + 4).unwrap_or(u16::MAX);
    let popup = centered_rect_fixed(width, height.min(area.height), area);
    clear_popup(frame, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded);
    let [text, _, buttons] = Layout::vertical([
        Constraint::Min(0),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(block.inner(popup));
    dialog.page.set(text.height);
    let max_scroll = max_scroll(&lines, text.height);
    let offset = keep_in_range(&dialog.scroll, max_scroll);
    frame.render_widget(block, popup);
    let shown = lines.iter().skip(offset.into()).take(text.height.into());
    frame.render_widget(Paragraph::new(shown.cloned().collect::<Vec<_>>()), text);
    draw_title(frame, view, popup, offset, max_scroll);
    draw_buttons(frame, view, dialog, buttons);
    max_scroll > 0
}

/// Everything that the dialog has to say, in lines of at most `width` columns.
fn lines_for(dialog: &PushDialog, width: usize) -> Rc<[Line<'static>]> {
    let mut last = dialog.lines.borrow_mut();
    if let Some((_, lines)) = last.as_ref().filter(|(last, _)| *last == width) {
        return lines.clone();
    }
    let lines: Rc<[Line<'static>]> = text_lines(&dialog.shows, width).into();
    *last = Some((width, lines.clone()));
    lines
}

fn text_lines(shows: &PushShows, inner_width: usize) -> Vec<Line<'static>> {
    match shows {
        PushShows::Asking => wrapped(
            [
                heading(tr("Asking the remote what it lacks…"), accent()),
                Line::from(""),
                Line::from(tr("Nothing is pushed before you have confirmed it.")),
            ],
            inner_width,
        ),
        PushShows::Plan(plan) => plan_lines(plan, inner_width),
        PushShows::UnderWay(push) => {
            let commits = commit_count(push.confirmed.commits);
            let since = clock(push.began_at, Timestamp::now());
            let what = fill(
                "Pushing {} to {} since {}",
                &[commits, push.confirmed.place(), since],
            );
            let rest = "It goes on while you use the board, and also if you close it. The status \
                        line says what has come of it.";
            wrapped(
                [
                    heading(&what, accent()),
                    Line::from(""),
                    Line::from(tr(rest)),
                ],
                inner_width,
            )
        }
        PushShows::Failed { place, why, said } => {
            let title = match place {
                Some(place) => fill("The push to {} has failed", &[place]),
                None => tr("This cannot be pushed").to_string(),
            };
            let mut lines = vec![heading(&title, red()), Line::from("")];
            lines.extend(plain(why));
            let quoted = Style::default().fg(muted_text());
            if !said.text.trim().is_empty() {
                lines.extend([
                    Line::from(""),
                    Line::styled(tr("What Git and the `pre-push` hook wrote:"), quoted),
                ]);
                lines.extend(plain(said.text.trim_end()));
            }
            if let Some(rest) = &said.rest {
                let path = rest.path.display().to_string();
                let gap = fill("… The middle is not shown. All of it is in {} …", &[path]);
                lines.extend([Line::from(""), Line::styled(gap, quoted), Line::from("")]);
                lines.extend(plain(rest.end.trim_end()));
            }
            wrapped(lines, inner_width)
        }
    }
}

/// The name of the dialog in its upper border, and if the text does not fit, where it is and the
/// buttons that turn its pages. They are far from those below: a finger that misses one of them must
/// not push anything.
fn draw_title(frame: &mut Frame, view: &BoardView, popup: Rect, offset: u16, max_scroll: u16) {
    const PAGES: [(&str, KeyCode, bool); 4] = [
        ("[▲▲]", KeyCode::Home, false),
        ("[ ▲ ]", KeyCode::PageUp, false),
        ("[ ▼ ]", KeyCode::PageDown, true),
        ("[▼▼]", KeyCode::End, true),
    ];
    let border = Rect {
        height: 1,
        ..popup.inner(Margin::new(1, 0))
    };
    let position = scroll_position(offset, max_scroll);
    let short = Line::from(format!(" {} ", tr("Push")));
    let long = Line::from(format!(" {}{position} ", tr("Push")));
    if max_scroll == 0 {
        frame.render_widget(short, border);
        return;
    }
    let all: u16 = PAGES.iter().map(|(label, ..)| width_of(label)).sum();
    // How much is between two of them, as wide as there is room for.
    let buttons = |gap: u16| all + 3 * gap + gap.min(1);
    let fits = |title: &Line, gap: u16| title.width() as u16 + buttons(gap) <= border.width;
    let gap = match fits(&long, 3) {
        true => 3,
        false => u16::from(fits(&Line::default(), 1)),
    };
    if fits(&long, gap) {
        frame.render_widget(long, border);
    } else {
        if fits(&short, gap) {
            frame.render_widget(short, border);
        }
        let below = Rect {
            y: popup.bottom().saturating_sub(1),
            ..border
        };
        let position = Line::from(format!(" {offset}/{max_scroll} "));
        frame.render_widget(position.right_aligned(), below);
    }

    let mut left = border.right().saturating_sub(buttons(gap)).max(border.x);
    for (label, key, is_down) in PAGES {
        let goes_on = if is_down {
            offset < max_scroll
        } else {
            offset > 0
        };
        let color = if goes_on { accent() } else { gray() };
        let width = width_of(label);
        let place = Rect {
            x: left,
            width,
            ..border
        };
        let place = place.intersection(border);
        frame.render_widget(Span::styled(label, Style::default().fg(color)), place);
        // Up to the next one, and the rows above and below belong to it as well.
        let reach = Rect {
            x: left.saturating_sub(gap / 2),
            y: border.y.saturating_sub(1),
            width: width + gap,
            height: border.y.min(1) + 2,
        };
        let reach = reach.intersection(frame.area());
        let target = Target::Key(key, KeyModifiers::NONE);
        view.targets.borrow_mut().add(reach, target);
        left += width + gap;
    }
}

fn width_of(label: &str) -> u16 {
    Span::raw(label).width() as u16
}

fn heading(text: &str, color: ratatui::style::Color) -> Line<'static> {
    let style = Style::default().fg(color).add_modifier(Modifier::BOLD);
    Line::styled(text.to_string(), style)
}

/// The lines of a text from elsewhere, without what a terminal takes for commands.
fn plain(text: &str) -> Vec<Line<'static>> {
    let lines = text.lines().map(|line| {
        // Of a line that was written over, such as a progress in percent, the last state counts.
        let line = line.trim_end_matches('\r');
        let line = line.rsplit('\r').next().unwrap_or_default();
        Line::from(without_escapes(&line.replace('\t', "    ")))
    });
    lines.collect()
}

/// `line` without colours and other control characters, which a hook may write.
fn without_escapes(line: &str) -> String {
    let mut plain = String::new();
    let mut characters = line.chars().peekable();
    while let Some(character) = characters.next() {
        if character == '\x1b' && characters.next_if_eq(&'[').is_some() {
            // Up to the letter that says what it does.
            characters.by_ref().find(|it| matches!(it, '@'..='~'));
        } else if !character.is_control() {
            plain.push(character);
        }
    }
    plain
}

/// Where it goes, and everything that goes there.
fn plan_lines(plan: &PushPlan, width: usize) -> Vec<Line<'static>> {
    let place = plan.place();
    let unpushed = &plan.unpushed;
    let question = match unpushed.commits {
        0 => heading(&fill("{} has all that is merged", &[&place]), accent()),
        commits => {
            let values = [commit_count(commits), place.clone()];
            heading(&fill("Push {} to {}?", &values), yellow())
        }
    };
    let mut lines = vec![question];
    let addresses = plan.addresses.iter();
    lines.extend(addresses.map(|address| Line::from(fill("Address: {}", &[address]))));
    let commit = short_commit(&plan.commit);
    if unpushed.commits == 0 {
        lines.push(Line::from(fill("It is at {} there.", &[commit])));
        return wrapped(lines, width);
    }
    lines.push(Line::from(match &plan.remote_commit {
        Some(there) => fill(
            "It is at {} there, and then at {}.",
            &[short_commit(there), commit],
        ),
        None => fill(
            "There is no such branch yet; the push creates it at {}.",
            &[commit],
        ),
    }));
    lines.push(Line::from(""));
    let items = match unpushed.items.len() {
        0 => tr("No item of this board was merged with them.").to_string(),
        items => fill("With the work of {}:", &[item_count(items)]),
    };
    lines.push(Line::from(items));
    let mut lines = wrapped(lines, width);
    for item in &unpushed.items {
        let key = Span::raw(format!("- {} ", item.key));
        let text = format!("{} · {}", item.title, status_label(item.status));
        let indent = blanks(&key);
        lines.extend(hanging(key, indent, &text, Style::default(), width));
    }
    lines
}

/// Next to each other, far enough apart for a finger.
fn draw_buttons(frame: &mut Frame, view: &BoardView, dialog: &PushDialog, area: Rect) {
    const GAP: u16 = 2 * REACH + 2;
    let (close, go) = match &dialog.shows {
        PushShows::Plan(_) if dialog.has_choice() => ("[ Cancel ]", Some("[ Push ]")),
        PushShows::Failed { .. } => ("[ Close ]", Some("[ Try again ]")),
        PushShows::Asking | PushShows::Plan(_) | PushShows::UnderWay(_) => ("[ Close ]", None),
    };
    let buttons = [(PushField::Close, close)].into_iter();
    let buttons = buttons.chain(go.map(|go| (PushField::Go, go)));
    let buttons = buttons.map(|(field, label)| {
        let style = if dialog.field == field {
            active_style()
        } else {
            Style::default().fg(gray())
        };
        (field, Line::styled(tr(label), style))
    });
    let buttons: Vec<_> = buttons.collect();
    let widths = buttons.iter().map(|(_, label)| label.width() as u16);
    let gaps = GAP * (buttons.len() as u16 - 1);
    let all = widths.sum::<u16>() + gaps;
    let mut left = area.x + area.width.saturating_sub(all) / 2;
    for (field, label) in buttons {
        let width = label.width() as u16;
        let place = Rect {
            x: left,
            width,
            ..area
        };
        let place = place.intersection(area);
        frame.render_widget(label, place);
        left += width + GAP;
        // The blank line above and the frame below belong to it as well.
        let reach = place.outer(Margin::new(REACH, 1));
        let reach = reach.intersection(frame.area());
        let mut targets = view.targets.borrow_mut();
        targets.add(reach, Target::Field(FormField::Push(field)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::service::push::Confirmed;
    use crate::service::push_apart::{BoardPush, Outcome, Rest, Said, Why};
    use crate::tui::app::Modal;
    use crate::tui::ui::modal_hints::tests::{open, unpushed};
    use crate::tui::ui::test_support::*;
    use crate::tui::ui::{draw, in_chinese};

    fn last_push(outcome: Option<Outcome>) -> BoardPush {
        BoardPush {
            confirmed: Confirmed::of(&PushPlan::sample("/origin.git", unpushed(3))),
            began_at: Timestamp::now(),
            outcome,
        }
    }

    fn rows(view: &BoardView, width: u16, height: u16) -> Vec<String> {
        let cells = screen_cells(width, height, |frame| draw(frame, view));
        cells.iter().map(|row| row.concat()).collect()
    }

    /// The lower border of the header.
    fn border(view: &BoardView, width: u16) -> String {
        rows(view, width, 24)[2].replace('─', "")
    }

    #[test]
    fn the_header_says_how_much_is_not_pushed() {
        let mut view = sample_view();
        assert_eq!(border(&view, 80), "└┘");
        view.unpushed = unpushed(3);
        assert_eq!(border(&view, 80), "└ 3 items not pushed (>) ┘");
        let chinese = in_chinese(|| border(&view, 80)).replace(' ', "");
        assert_eq!(chinese, "└3项未推送(>)┘");
        view.unpushed = unpushed(1);
        assert_eq!(border(&view, 80), "└ 1 item not pushed (>) ┘");
        // Somebody has committed to the Base Branch without an item.
        view.unpushed.items.clear();
        assert_eq!(border(&view, 80), "└ 2 commits not pushed (>) ┘");
        assert_eq!(border(&view, 20), "└ ↑2 (>) ┘");

        view.push = Some(last_push(None));
        assert_eq!(border(&view, 80), "└ pushing… (>) ┘");
        let why = Why::Other("no".to_string());
        view.push = Some(last_push(Some(Outcome::Failed(why))));
        assert_eq!(border(&view, 80), "└ push failed (>) ┘");
        view.keymap =
            crate::tui::app::Keymap::from_config(&[("edit".to_string(), ">".to_string())].into());
        assert_eq!(border(&view, 80), "└ push failed ┘", "it has no key");
    }

    /// Nothing else says that there is a new version.
    #[test]
    fn the_new_version_has_its_place_next_to_it() {
        let mut view = sample_view();
        view.new_version = true;
        view.unpushed = unpushed(3);
        let wide = "└ New version · press q and reopen the board  3 items not pushed (>) ┘";
        assert_eq!(border(&view, 80), wide);
        for (width, shown) in [
            (50, "└ New: q, then reopen  3 items not pushed (>) ┘"),
            (30, "└ New: q, reopen  ↑3 (>) ┘"),
        ] {
            assert_eq!(border(&view, width), shown);
        }
    }

    #[test]
    fn a_finger_finds_it_in_all_rows_of_the_header() {
        let mut view = sample_view();
        for (width, shown) in [(80, true), (80, false), (20, true)] {
            view.unpushed = unpushed(if shown { 3 } else { 0 });
            rows(&view, width, 24);
            let targets = view.targets.borrow();
            for y in 0..3 {
                let last = targets.at(width - 1, y);
                assert_eq!(last == Some(Target::Push), shown, "{width} {y}");
                assert_eq!(targets.at(0, y), None, "{width} {y}");
            }
            assert_ne!(targets.at(width - 1, 3), Some(Target::Push));
        }
    }

    #[test]
    fn the_buttons_stay_in_a_small_window() {
        let mut view = sample_view();
        open(&mut view, Modal::Push);
        let plan = PushPlan::sample("https://host/a/long/path/to/a/project.git", unpushed(40));
        view.push_dialog = Some(PushDialog::new(PushShows::Plan(Box::new(plan))));
        for (width, height) in [(30, 10), (40, 12), (80, 24), (200, 50)] {
            let place = format!("{width}x{height}");
            let shown = rows(&view, width, height).join("\n");
            assert!(shown.contains("Push 80 commits to"), "{place}: {shown}");
            let targets = view.targets.borrow();
            for (label, field) in [
                ("[ Cancel ]", PushField::Close),
                ("[ Push ]", PushField::Go),
            ] {
                let rows = shown.lines().enumerate();
                let mut found = rows.filter_map(|(y, row)| Some((row.find(label)?, y, row)));
                let (at, y, row) = found.next().expect("the button");
                let x = row[..at].chars().count() as u16;
                let y = y as u16;
                let target = Some(Target::Field(FormField::Push(field)));
                for (x, y) in [
                    (x, y),
                    (x + label.len() as u16 - 1, y),
                    (x - REACH, y - 1),
                    (x + 1, y + 1),
                ] {
                    assert_eq!(targets.at(x, y), target, "{place} {label} {x} {y}");
                }
            }
        }
    }

    #[test]
    fn the_page_buttons_are_there_if_the_text_does_not_fit() {
        const PAGES: [(&str, KeyCode); 4] = [
            ("[▲▲]", KeyCode::Home),
            ("[ ▲ ]", KeyCode::PageUp),
            ("[ ▼ ]", KeyCode::PageDown),
            ("[▼▼]", KeyCode::End),
        ];
        let mut view = sample_view();
        open(&mut view, Modal::Push);
        let plan = |items| {
            let plan = PushPlan::sample("/origin.git", unpushed(items));
            Some(PushDialog::new(PushShows::Plan(Box::new(plan))))
        };
        view.push_dialog = plan(3);
        let shown = rows(&view, 80, 24).join("\n");
        assert!(!shown.contains('▲') && shown.contains(" Push ─"), "{shown}");

        view.push_dialog = plan(400);
        for (width, height, title) in [
            (80, 24, "╭ Push · 0/386 ─"),
            (34, 12, "╭ Push [▲▲]"),
            (26, 9, "╭"),
        ] {
            let place = format!("{width}x{height}");
            let shown = rows(&view, width, height);
            let (top, border) = (0..)
                .zip(&shown)
                .find(|(_, row)| row.contains('▲'))
                .unwrap();
            assert!(border.contains(title), "{place}: {border}");
            let has_position = shown.iter().any(|row| row.contains("0/"));
            assert!(has_position, "{place}: {shown:?}");
            let targets = view.targets.borrow();
            let place_of = |label: &str| {
                let at = border.find(label).expect("the button");
                border[..at].chars().count() as u16
            };
            for (label, key) in PAGES {
                let x = place_of(label);
                let target = Some(Target::Key(key, KeyModifiers::NONE));
                for y in top..=top + 1 {
                    assert_eq!(targets.at(x, y), target, "{place} {label}");
                    assert_eq!(targets.at(x + width_of(label) - 1, y), target, "{place}");
                }
            }
            // No finger gets between two of them.
            let all = place_of(PAGES[0].0)..place_of(PAGES[3].0);
            assert!(
                all.into_iter().all(|x| targets.at(x, top).is_some()),
                "{place}"
            );
            // Those that push something are not next to them.
            let below = targets.at(width / 2, top + 2);
            assert_eq!(below, None, "{place}");
        }
    }

    /// Neither the last line before the gap nor the first one after it gets lost.
    #[test]
    fn what_was_left_out_of_a_long_log_is_named() {
        let mut view = sample_view();
        open(&mut view, Modal::Push);
        let rest = Rest {
            path: "/state/log".into(),
            end: "test 9 failed\n".to_string(),
        };
        view.push_dialog = Some(PushDialog::new(PushShows::Failed {
            place: Some("origin/main".to_string()),
            why: "no".to_string(),
            said: Said {
                text: "test 1 failed\n".to_string(),
                rest: Some(rest),
            },
        }));
        let shown = rows(&view, 80, 24).join("\n");
        let texts = [
            "test 1 failed",
            "All of it is in /state/log",
            "test 9 failed",
        ];
        let places = texts.map(|text| shown.find(text).unwrap_or_else(|| panic!("no {text}")));
        assert!(places.is_sorted(), "{shown}");
    }

    #[test]
    fn what_a_hook_writes_is_shown_without_its_colours() {
        let said = "\x1b[31mred\x1b[0m\ttext\r\nWriting 10%\rWriting 100%\n\x07bell";
        let lines: Vec<String> = plain(said).iter().map(ToString::to_string).collect();
        assert_eq!(lines, ["red    text", "Writing 100%", "bell"]);
    }
}
