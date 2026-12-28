//! The list of Follow-ups, and what the details of an item say about its own.

use std::ops::Range;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::i18n::{WORDING, fill, tr};
use super::reports::{highlight_rows, report_popup, show_rows};
use super::theme::{muted_text, yellow};
use super::wrap::{blanks, hanging, wrapped};
use super::{keep_in_range, max_scroll};
use crate::domain::{FollowUp, FollowUpState};
use crate::tui::app::{BoardView, FollowUpsView, Target};

/// What became of it.
fn state_text(follow_up: &FollowUp) -> String {
    match (&follow_up.filed_as, follow_up.state) {
        (Some(key), _) => fill("filed as {}", &[key]),
        (None, FollowUpState::Dismissed) => tr("dismissed").to_string(),
        (None, _) => tr("open").to_string(),
    }
}

/// The Follow-ups that were found on an item, for its details. `None` without any.
pub(super) fn item_follow_ups(view: &BoardView, key: &str) -> Option<String> {
    let own = view.follow_ups.iter().filter(|it| it.item == key);
    let entries = own.map(|follow_up| {
        let author = follow_up.author(WORDING);
        let state = state_text(follow_up);
        format!("#{} {} · {author} · {state}", follow_up.id, follow_up.text)
    });
    let entries: Vec<String> = entries.collect();
    (!entries.is_empty()).then(|| entries.join("\n"))
}

/// Where an item is from that was made of a Follow-up.
pub(super) fn item_origin(view: &BoardView, key: &str) -> Option<String> {
    let mut follow_ups = view.follow_ups.iter();
    let origin = follow_ups.find(|it| it.filed_as.as_deref() == Some(key))?;
    let values = [&origin.id.to_string(), &origin.item];
    Some(fill("follow-up #{} of {}", &values))
}

/// The list in lines of at most `width` columns, and which of them each entry has.
fn list_lines(view: &BoardView, width: usize) -> (Vec<Line<'static>>, Vec<Range<usize>>) {
    let listed = view.listed_follow_ups();
    let muted = Style::default().fg(muted_text());
    if listed.is_empty() {
        let text = if view.follow_ups.is_empty() {
            tr("Agents have not left anything for later.")
        } else {
            tr("No follow-up is open.")
        };
        let lines = wrapped([Line::from(Span::styled(text, muted))], width);
        return (lines, Vec::new());
    }

    let selected = view.selected_follow_up();
    let mut entries = Vec::with_capacity(listed.len());
    let mut lines = Vec::new();
    for (index, follow_up) in listed.into_iter().enumerate() {
        let is_selected = Some(index) == selected;
        let (cursor, style) = if is_selected {
            ("▸", Style::default().add_modifier(Modifier::BOLD))
        } else {
            (" ", Style::default())
        };
        let mark = Span::styled(format!("{cursor} #{} ", follow_up.id), style);
        let blank = blanks(&mark);
        let first = lines.len();
        lines.extend(hanging(mark, blank.clone(), &follow_up.text, style, width));
        let about = format!(
            "{} · {} · {} {}",
            state_text(follow_up),
            follow_up.author(WORDING),
            follow_up.item,
            follow_up.item_title
        );
        lines.extend(hanging(blank.clone(), blank, &about, muted, width));
        entries.push(first..lines.len());
        lines.push(Line::from(""));
    }
    // The blank line is between them.
    lines.pop();
    (lines, entries)
}

pub(super) fn draw_follow_ups(
    frame: &mut Frame,
    view: &BoardView,
    list: &FollowUpsView,
    area: Rect,
) -> bool {
    let open = view.follow_ups.iter().filter(|it| it.is_open()).count();
    let open = fill("{} open", &[open.to_string()]);
    let title = format!(" {} · {open} ", tr("Follow-ups"));
    let [content, footer] = report_popup(frame, title, false, area);

    let (lines, entries) = list_lines(view, usize::from(content.width));
    let selected = view.selected_follow_up().and_then(|row| entries.get(row));
    if let Some(selected) = selected
        && list.show_selected.take()
    {
        show_rows(&list.scroll, &lines, selected, content.height);
    }
    let max_scroll = max_scroll(&lines, content.height);
    let offset = keep_in_range(&list.scroll, max_scroll);
    frame.render_widget(Paragraph::new(lines).scroll((offset, 0)), content);
    if let Some(selected) = selected {
        highlight_rows(frame, selected, offset, content);
    }
    let mut targets = view.targets.borrow_mut();
    for (line, row) in (usize::from(offset)..).zip(content.rows()) {
        // Between two entries there is none.
        if let Some(entry) = entries.iter().position(|lines| lines.contains(&line)) {
            targets.add(row, Target::Entry(entry));
        }
    }
    drop(targets);

    let message = list.message.as_deref().unwrap_or_default();
    let message = Span::styled(message.to_string(), Style::default().fg(yellow()));
    frame.render_widget(Paragraph::new(Line::from(message)), footer);
    max_scroll > 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::app::ItemDetailView;
    use crate::tui::ui::details::{draw_details, draw_item_detail};
    use crate::tui::ui::i18n::{Locale, TEST_LOCALE};
    use crate::tui::ui::test_support::*;

    /// The rows of a screen without the blanks at their ends.
    fn rows(height: u16, draw: impl FnOnce(&mut Frame)) -> Vec<String> {
        let cells = screen_cells(100, height, draw);
        let rows = cells.iter().map(|row| row.concat());
        rows.map(|row| row.trim_matches([' ', '│']).to_string())
            .collect()
    }

    fn list_rows(view: &BoardView, height: u16) -> Vec<String> {
        let list = view.follow_up_list.as_ref().expect("the list");
        rows(height, |frame| {
            draw_follow_ups(frame, view, list, frame.area());
        })
    }

    fn list_view(all: bool) -> BoardView {
        let mut view = sample_view();
        view.follow_ups = follow_ups();
        view.follow_up_list = Some(FollowUpsView {
            all,
            ..FollowUpsView::default()
        });
        view
    }

    #[test]
    fn the_list_says_who_left_what_and_what_became_of_it() {
        for (locale, title, states) in [
            (
                Locale::En,
                "Follow-ups · 1 open",
                [
                    "open · Reviewer 乙 · S-1 上传",
                    "filed as S-3 · Developer Agent 乙 · S-1 上传",
                    "dismissed · Completion Report · S-1 上传",
                ],
            ),
            (
                Locale::Zh,
                "遗留事项 · 1 条未处理",
                [
                    "未处理 · 审核者 乙 · S-1 上传",
                    "已转为 S-3 · 实现 Agent 乙 · S-1 上传",
                    "不处理 · 完工报告 · S-1 上传",
                ],
            ),
        ] {
            TEST_LOCALE.set(Some(locale));
            let texts = ["▸ #1 重试没有上限", "#2 没有记录大小", "#3 可以再快一点"];
            for (all, count) in [(false, 1), (true, 3)] {
                let view = list_view(all);
                let rows = list_rows(&view, 40);
                assert!(rows.iter().any(|row| row.contains(title)), "{rows:?}");
                for (index, (text, state)) in texts.iter().zip(states).enumerate() {
                    let at = rows.iter().position(|row| row == text);
                    assert_eq!(at.is_some(), index < count, "{text} in {rows:?}");
                    if let Some(at) = at {
                        assert_eq!(rows[at + 1], state);
                    }
                }
            }
        }
    }

    #[test]
    fn the_selected_one_comes_into_view() {
        let mut view = list_view(false);
        view.follow_ups = (1..=30).map(|id| follow_up(id, "S-1", "慢")).collect();
        for selected in [1, 30, 12] {
            let list = view.follow_up_list.as_mut().unwrap();
            list.selected = selected;
            list.show_selected.set(true);
            let rows = list_rows(&view, 20);
            let row = format!("▸ #{selected} 慢");
            assert!(rows.contains(&row), "{row} in {rows:?}");
        }
    }

    #[test]
    fn the_details_name_the_follow_ups_of_an_item_and_what_it_was_made_of() {
        let mut view = sample_view();
        view.selected_col = 1;
        view.follow_ups = follow_ups();
        let origin = FollowUp {
            state: FollowUpState::Filed,
            filed_as: Some("S-1".to_string()),
            ..follow_up(4, "S-9", "上传重试")
        };
        view.follow_ups.push(origin);
        let detail = ItemDetailView {
            item: view.items[0].clone(),
            events: Vec::new(),
            scroll: Default::default(),
        };
        let entries = [
            "#1 重试没有上限 · Reviewer 乙 · open",
            "#2 没有记录大小 · Developer Agent 乙 · filed as S-3",
            "#3 可以再快一点 · Completion Report · dismissed",
        ];

        let panel = rows(60, |frame| draw_details(frame, &view, frame.area()));
        let at = panel.iter().position(|row| row.starts_with("follow-ups:"));
        let at = at.expect("the follow-ups");
        assert_eq!(panel[at], format!("follow-ups:  {}", entries[0]));
        assert_eq!(panel[at + 1..at + 3], entries[1..]);
        let from = "from:        follow-up #4 of S-9".to_string();
        assert!(panel.contains(&from), "{panel:?}");

        let overlay = rows(60, |frame| {
            draw_item_detail(frame, &view, &detail, frame.area());
        });
        let at = overlay.iter().position(|row| row == "Follow-ups");
        let at = at.expect("the section");
        assert_eq!(overlay[at + 1..at + 4], entries);
        let from = "from         follow-up #4 of S-9".to_string();
        assert!(overlay.contains(&from), "{overlay:?}");
    }
}
