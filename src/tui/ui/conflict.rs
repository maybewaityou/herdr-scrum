//! The overlay with what the human and somebody else have changed in the same item of the board of
//! another Machine.

use ratatui::Frame;
use ratatui::layout::{Margin, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};

use super::answers::Answers;
use super::dialogs::scroll_position;
use super::i18n::{edited_field_label, fill, tr};
use super::marks::difficulty_label;
use super::theme::{muted_text, yellow};
use super::wrap::wrapped;
use super::{centered_rect_fixed, clear_popup, keep_in_range, max_scroll};
use crate::domain::{Difficulty, EditedField, ItemKind};
use crate::tui::app::{BoardView, ConflictDialog, Modal};

/// Show both texts of each field, one below the other: they can be long, and a pane is narrow.
/// Returns whether there is more than fits.
pub(super) fn draw_conflict(
    frame: &mut Frame,
    view: &BoardView,
    dialog: &ConflictDialog,
    area: Rect,
) -> bool {
    let main = view.joined.as_ref().map(|it| it.main_machine.as_str());
    let main = view.display_name(main.unwrap_or_default());
    let width = area.width.saturating_sub(4).min(100);
    let inner_width = usize::from(width.saturating_sub(4)).max(1);
    let lines = wrapped(lines(dialog, view, main), inner_width);
    let answers = Answers::of(view, Modal::EditConflict, width);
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
    let title = fill("{}: changed by others too", &[&dialog.item_key]);
    let block = block.title(format!(" {title}{} ", scroll_position(offset, max_scroll)));
    frame.render_widget(block, popup);
    let inner = inner.inner(Margin::new(1, 0));
    frame.render_widget(Paragraph::new(lines).scroll((offset, 0)), inner);
    answers.draw(frame, view, popup, area);
    max_scroll > 0
}

fn lines(dialog: &ConflictDialog, view: &BoardView, main: &str) -> Vec<Line<'static>> {
    let muted = Style::default().fg(muted_text());
    let mut lines = vec![Line::from(fill(
        "Nothing was saved. Since you began, this has changed on {} as well:",
        &[main],
    ))];
    let conflicts = &dialog.kept.conflicts;
    for conflict in conflicts {
        let bold = Style::default().add_modifier(Modifier::BOLD);
        lines.push(Line::default());
        lines.push(Line::styled(edited_field_label(conflict.field), bold));
        lines.push(Line::styled(fill("On {} now:", &[main]), muted));
        let field = conflict.field;
        let now = conflict.now.as_deref();
        let same = now.map_or((0, 0), |now| same_lines(now, &conflict.mine));
        match now {
            Some(now) => lines.extend(text(&field_value(view, field, now), same)),
            None => lines.push(Line::styled(
                tr("too long for the answer; the next copy shows it"),
                Style::default().fg(yellow()),
            )),
        }
        lines.push(Line::styled(tr("Yours:"), muted));
        lines.extend(text(&field_value(view, field, &conflict.mine), same));
    }
    let has_both = |field: &EditedField| conflicts.iter().any(|it| it.field == *field);
    let others = EditedField::ALL
        .into_iter()
        .filter(|field| !has_both(field));
    let others = others.filter(|field| dialog.kept.wish.edit.text_of(*field).is_some());
    let others: Vec<_> = others.map(edited_field_label).collect();
    if !others.is_empty() {
        lines.push(Line::default());
        let others = others.join(", ");
        lines.push(Line::styled(
            fill("Only you have changed: {}", &[&others]),
            muted,
        ));
    }
    lines
}

/// What a field says, as the cards and the details say it.
fn field_value(view: &BoardView, field: EditedField, value: &str) -> String {
    let text = value.trim();
    if text.is_empty() {
        return value.to_string();
    }
    match field {
        EditedField::Kind => match text.parse::<ItemKind>() {
            Ok(kind) => tr(kind.label()).to_string(),
            Err(_) => value.to_string(),
        },
        EditedField::Priority => match text.parse::<u8>() {
            Ok(priority) => format!("P{priority}"),
            Err(_) => value.to_string(),
        },
        EditedField::Points => match text.parse::<u32>() {
            Ok(points) => fill("{}pt", &[points.to_string()]),
            Err(_) => value.to_string(),
        },
        EditedField::Difficulty => match text.parse::<Difficulty>() {
            Ok(difficulty) => difficulty_label(difficulty),
            Err(_) => value.to_string(),
        },
        EditedField::EstimateMinutes | EditedField::SpentMinutes => match text.parse::<u32>() {
            Ok(minutes) => fill("{} min", &[minutes.to_string()]),
            Err(_) => value.to_string(),
        },
        EditedField::Machine => view.display_name(text).to_string(),
        _ => value.to_string(),
    }
}

/// How many lines at the beginning and at the end of both texts are the same. What is different in
/// a long description would be hard to find otherwise. One is left on each side, to see where it is.
fn same_lines(now: &str, mine: &str) -> (usize, usize) {
    let (now, mine): (Vec<&str>, Vec<&str>) = (now.lines().collect(), mine.lines().collect());
    let count = |pairs: &mut dyn Iterator<Item = (&&str, &&str)>| {
        pairs.take_while(|(one, other)| one == other).count()
    };
    let first = count(&mut now.iter().zip(&mine));
    let rest = now.len().min(mine.len()) - first;
    let last = count(&mut now.iter().rev().zip(mine.iter().rev()).take(rest));
    let hidden = |same: usize| match same.saturating_sub(1) {
        // The line that says so takes as much room.
        1 => 0,
        hidden => hidden,
    };
    (hidden(first), hidden(last))
}

/// The `text` without so many lines at its beginning and its end.
fn text(text: &str, (first, last): (usize, usize)) -> Vec<Line<'static>> {
    let muted = Style::default().fg(muted_text());
    if text.trim().is_empty() {
        return vec![Line::styled(tr("(nothing)"), muted)];
    }
    let same = |count: usize| {
        let text = fill("  … {} lines are the same", &[count.to_string()]);
        (count > 0).then(|| Line::styled(text, muted))
    };
    let count = text.lines().count();
    let lines = text.lines().skip(first).take(count - first - last);
    let lines = lines.map(|line| Line::from(format!("  {line}")));
    same(first)
        .into_iter()
        .chain(lines)
        .chain(same(last))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::i18n::in_chinese;
    use super::super::test_support::sample_view;
    use super::*;
    use crate::domain::ItemEdit;
    use crate::service::edit_elsewhere::{Conflict, KeptEdit, Wish};
    use EditedField::*;

    fn shown(now: &str, mine: &str) -> [Vec<String>; 2] {
        let same = same_lines(now, mine);
        [now, mine].map(|it| text(it, same).iter().map(ToString::to_string).collect())
    }

    fn dialog(fields: &[(EditedField, &str, &str)]) -> ConflictDialog {
        let conflicts = fields.iter().map(|&(field, now, mine)| Conflict {
            field,
            now: Some(now.to_string()),
            mine: mine.to_string(),
        });
        ConflictDialog {
            item_key: "S-1".to_string(),
            kept: KeptEdit {
                wish: Wish {
                    edit: ItemEdit::default(),
                    seen: ItemEdit::default(),
                    text: String::new(),
                },
                conflicts: conflicts.collect(),
            },
            scroll: std::cell::Cell::default(),
        }
    }

    fn view() -> BoardView {
        let mut view = sample_view();
        view.machine_aliases
            .insert("mini".to_string(), "小机".to_string());
        view
    }

    fn rows(dialog: &ConflictDialog, view: &BoardView) -> Vec<String> {
        let lines = lines(dialog, view, "mac");
        let lines = lines.iter().map(|line| line.to_string());
        lines.map(|line| line.trim().to_string()).collect()
    }

    fn assert_shows(rows: &[String], expected: &[&str]) {
        for expected in expected {
            assert!(
                rows.iter().any(|row| row == expected),
                "{expected}: {rows:?}"
            );
        }
    }

    /// What the cards and the details call each value, in both languages.
    #[test]
    fn every_field_says_what_the_cards_and_the_details_say() {
        let fields = [
            (Title, "theirs", "mine"),
            (Kind, "bug", "story"),
            (Priority, "1", "2"),
            (Points, "8", "3"),
            (Difficulty, "hard", "easy"),
            (Labels, "web, api", "cli"),
            (ExternalRef, "GH-7", "GH-8"),
            (DueOn, "2027-02-01", "2027-03-01"),
            (EstimateMinutes, "90", "30"),
            (SpentMinutes, "60", "15"),
            (Machine, "mini", ""),
            (BaseBranch, "develop", "main"),
            (Description, "why", "because"),
            (Acceptance, "- works", "- also works"),
        ];
        let (dialog, view) = (dialog(&fields), view());
        let english = rows(&dialog, &view);
        assert_shows(
            &english,
            &[
                "theirs",
                "mine",
                "fix",
                "feature",
                "P1",
                "P2",
                "8pt",
                "3pt",
                "▲ hard",
                "▽ easy",
                "web, api",
                "cli",
                "GH-7",
                "GH-8",
                "2027-02-01",
                "2027-03-01",
                "90 min",
                "30 min",
                "60 min",
                "15 min",
                "小机",
                "(nothing)",
                "develop",
                "main",
                "why",
                "because",
                "- works",
                "- also works",
            ],
        );
        in_chinese(|| {
            let chinese = rows(&dialog, &view);
            assert_shows(
                &chinese,
                &[
                    "修复",
                    "功能",
                    "P1",
                    "P2",
                    "8点",
                    "3点",
                    "▲ 困难",
                    "▽ 简单",
                    "web, api",
                    "小机",
                    "（空）",
                    "2027-02-01",
                    "90 分钟",
                    "15 分钟",
                    "develop",
                    "main",
                    "why",
                    "because",
                    "- works",
                    "- also works",
                ],
            );
            for raw in ["bug", "story", "hard", "easy"] {
                assert!(
                    !chinese.iter().any(|row| row.contains(raw)),
                    "{raw}: {chinese:?}"
                );
            }
        });
    }

    #[test]
    fn a_long_text_shows_where_the_two_are_different() {
        let all = |change: &str| {
            let lines = (1..=9).map(|line| line.to_string());
            let lines: Vec<String> = lines.collect();
            lines.join("\n").replace('5', change)
        };
        let [now, mine] = shown(&all("5"), &all("mine\n5"));
        let (above, below) = ("  … 3 lines are the same", "  … 4 lines are the same");
        assert_eq!(now, [above, "  4", "  5", below]);
        assert_eq!(mine, [above, "  4", "  mine", "  5", below]);

        assert_eq!(shown("one", "other"), [["  one"], ["  other"]]);
        assert_eq!(shown("", "other"), [["(nothing)"], ["  other"]]);
        // One is the beginning of the other, or has the same line more often.
        let [now, mine] = shown("a\na\na", "a\na\na\na");
        assert_eq!(now, ["  … 2 lines are the same", "  a"]);
        assert_eq!(mine, ["  … 2 lines are the same", "  a", "  a"]);
        assert_eq!(shown("a\nb", "a\nc"), [["  a", "  b"], ["  a", "  c"]]);
    }
}
