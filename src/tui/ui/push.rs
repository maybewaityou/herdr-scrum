//! What is not pushed yet, in the lower border of the header, and the question whether to push it.

use crossterm::event::{KeyCode, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Margin, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};

use super::i18n::{fill, tr};
use super::push_text::{Position, PushText};
use super::theme::{accent, gray, muted_text, red};
use super::{active_style, centered_rect_fixed, clear_popup};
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

pub(super) fn item_count(items: usize) -> String {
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
    let said = PushText::of(dialog, usize::from(width.saturating_sub(2)).max(1));

    // The frame, a blank line and the buttons.
    let height = said.height().saturating_add(4);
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
    let (lines, position) = said.show(text.height);
    frame.render_widget(block, popup);
    frame.render_widget(Paragraph::new(lines), text);
    draw_title(frame, view, popup, position);
    if matches!(dialog.shows, PushShows::Failed { .. }) {
        // The question has none: a finger that misses it there could push something.
        draw_scroll_bar(frame, view, popup, text, position);
    }
    draw_buttons(frame, view, dialog, buttons);
    position.of > 0
}

/// The name of the dialog in its upper border, and if the text does not fit, where it is and the
/// buttons that turn its pages. They are far from those below: a finger that misses one of them must
/// not push anything.
fn draw_title(frame: &mut Frame, view: &BoardView, popup: Rect, position: Position) {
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
    let short = Line::from(format!(" {} ", tr("Push")));
    let long = Line::from(format!(" {} · {} ", tr("Push"), position.text()));
    if position.of == 0 {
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
        let text = Line::from(format!(" {} ", position.text()));
        frame.render_widget(text.right_aligned(), below);
    }

    let mut left = border.right().saturating_sub(buttons(gap)).max(border.x);
    for (label, key, is_down) in PAGES {
        let goes_on = match is_down {
            true => position.at < position.of,
            false => position.at > 0,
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

/// On the right side of the frame next to the `text`, if that does not fit. A tap on it goes there
/// at once: to turn all pages of a long log would take a finger hours.
fn draw_scroll_bar(
    frame: &mut Frame,
    view: &BoardView,
    popup: Rect,
    text: Rect,
    position: Position,
) {
    // The first line belongs to the buttons above it.
    let (top, last) = (text.y + 1, text.height.saturating_sub(2));
    if position.of == 0 || last == 0 {
        return;
    }
    let side = popup.right().saturating_sub(1);
    let at = u32::from(position.at) * u32::from(last) / u32::from(position.of);
    for row in 0..=last {
        let y = top + row;
        if u32::from(row) == at {
            let thumb = Span::styled("█", Style::default().fg(accent()));
            frame.render_widget(thumb, Rect::new(side, y, 1, 1));
        }
        let reach = Rect::new(side.saturating_sub(1), y, 2 + REACH, 1);
        let reach = reach.intersection(frame.area());
        let target = Target::Scroll(row, last);
        view.targets.borrow_mut().add(reach, target);
    }
}

fn width_of(label: &str) -> u16 {
    Span::raw(label).width() as u16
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

    use jiff::Timestamp;

    use crate::service::push::{Confirmed, PushPlan};
    use crate::service::push_apart::{BoardPush, Outcome, Said, Why};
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

    /// The side of the frame next to a long log, for a finger that goes to the middle of it.
    #[test]
    fn a_reason_that_does_not_fit_has_a_scroll_bar() {
        let mut view = sample_view();
        open(&mut view, Modal::Push);
        let failed = |lines: usize| {
            let text: String = (1..=lines).map(|line| format!("test {line}\n")).collect();
            Some(PushDialog::new(PushShows::Failed {
                place: Some("origin/main".to_string()),
                why: "no".to_string(),
                said: Said::sample(&text),
            }))
        };
        for (lines, width, height, first, last) in [
            (3, 80, 24, "", ""),
            (400, 80, 24, "0/386", "386/386"),
            (400, 34, 12, "0/400", "400/400"),
            (9_000, 80, 24, "0%", "100%"),
            (9_000, 34, 12, "0%", "100%"),
        ] {
            let place = format!("{lines} lines, {width}x{height}");
            view.push_dialog = failed(lines);
            let shown = rows(&view, width, height);
            let all = || Rect::new(0, 0, width, height).positions();
            let at = |target| {
                let targets = view.targets.borrow();
                let hits = all().filter(|it| targets.at(it.x, it.y) == target);
                hits.collect::<Vec<_>>()
            };
            let bars = all().filter_map(|it| match view.targets.borrow().at(it.x, it.y) {
                Some(Target::Scroll(_, last)) => Some(last),
                _ => None,
            });
            let Some(end) = bars.last() else {
                assert_eq!(lines, 3, "{place}");
                assert!(!shown.concat().contains('█'), "{place}");
                continue;
            };
            assert!(shown.concat().contains(first), "{place}: {shown:?}");
            for row in 0..=end {
                let cells = at(Some(Target::Scroll(row, end)));
                assert!(cells.len() >= 3, "{place}: too narrow for a finger");
                let dialog = view.push_dialog.as_ref().expect("the dialog");
                dialog.goes_to.set(Some((row, end)));
                let shown = screen_cells(width, height, |frame| draw(frame, &view));
                // That is where the thumb is then.
                let y = usize::from(cells[0].y);
                let thumb = |y: usize| shown[y].iter().any(|cell| cell == "█");
                let near = (y.saturating_sub(1)..=y + 1).any(thumb);
                assert!(near, "{place}: {row} of {end}");
                if row == end {
                    let shown = shown.concat().concat();
                    assert!(shown.contains(last), "{place}: {shown}");
                    assert!(shown.contains(&format!("test {lines} ")), "{place}");
                }
            }
        }
        // A finger that misses it there could push something.
        let plan = PushPlan::sample("/origin.git", unpushed(400));
        view.push_dialog = Some(PushDialog::new(PushShows::Plan(Box::new(plan))));
        assert!(!rows(&view, 80, 24).concat().contains('█'));
    }
}
