//! Burndown, cumulative flow and swimlane overlays.

use jiff::civil::Date;
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::Marker;
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Axis, Block, BorderType, Borders, Chart, Clear, Dataset, GraphType, Paragraph, Wrap,
};

use super::i18n::tr;
use super::theme::{accent, muted_text, status_color};
use super::{centered_rect, fit_line};
use crate::domain::{Item, SprintSnapshot, Status};
use crate::tui::app::{BurndownView, CfdView, SwimlaneGroup, SwimlaneView};

pub(super) fn draw_burndown(frame: &mut Frame, burndown: &BurndownView, area: Rect) {
    let popup = centered_rect(90, 80, area);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {} · {} ", tr("Burndown"), burndown.sprint.name));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    if inner.height < 6 {
        return;
    }

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(3)])
        .split(inner);

    let mut header = vec![Line::from(format!(
        "{} → {} · {}",
        burndown.sprint.starts_on, burndown.sprint.ends_on, burndown.sprint.state
    ))];
    if let Some(capacity) = burndown.sprint.capacity_points {
        header.push(Line::from(format!("{} {capacity}", tr("capacity"))));
    }
    if let Some(last) = burndown.snapshots.last() {
        header.push(Line::from(format!(
            "{} {} · {} {}",
            tr("remaining"),
            last.remaining_points,
            tr("done"),
            last.done_points
        )));
    }
    frame.render_widget(Paragraph::new(header), chunks[0]);

    if burndown.snapshots.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::from(tr(
                "No snapshots recorded. Run `herdr-scrum report snapshot` while the sprint is active.",
            )))
            .block(Block::default().borders(Borders::ALL))
            .wrap(Wrap { trim: true }),
            chunks[1],
        );
        return;
    }

    // Plot against the sprint's real dates so a day without a snapshot leaves
    // a real gap instead of being squeezed out of the line.
    let range = burndown.sprint.date_range();
    let series = |value: fn(&SprintSnapshot) -> u32| -> Vec<(f64, f64)> {
        match range {
            Some((start, _)) => burndown
                .snapshots
                .iter()
                .filter_map(|snapshot| {
                    let day: Date = snapshot.day.parse().ok()?;
                    let offset = i64::from((day - start).get_days());
                    Some((offset as f64, f64::from(value(snapshot))))
                })
                .collect(),
            None => burndown
                .snapshots
                .iter()
                .enumerate()
                .map(|(index, snapshot)| (index as f64, f64::from(value(snapshot))))
                .collect(),
        }
    };
    let data = series(|snapshot| snapshot.remaining_points);
    // Scope (remaining + done): a rising line is work added mid-sprint, which
    // the remaining line alone would make look like slower delivery.
    let scope = series(|snapshot| snapshot.remaining_points + snapshot.done_points);
    let days = burndown
        .sprint
        .total_days()
        .and_then(|days| usize::try_from(days).ok())
        .unwrap_or_else(|| burndown.snapshots.len().max(1))
        .max(1);
    let max_x = (days - 1).max(1) as f64;
    let ideal_total = burndown
        .sprint
        .ideal_burndown_total(&burndown.snapshots)
        .unwrap_or(0);
    let ideal: Vec<(f64, f64)> = if ideal_total > 0 {
        vec![(0.0, f64::from(ideal_total)), (max_x, 0.0)]
    } else {
        Vec::new()
    };
    let max_y = f64::from(
        burndown
            .snapshots
            .iter()
            .map(|snapshot| snapshot.remaining_points + snapshot.done_points)
            .max()
            .unwrap_or(0)
            .max(ideal_total)
            .max(1),
    );
    let x_labels: Vec<Line<'static>> = match range {
        Some((start, _)) => {
            // One slot per day keeps every label aligned with its date; long
            // sprints thin the labels out but keep the empty slots.
            let step = days.div_ceil(14);
            let mut labels = vec![Line::from(""); days];
            for snapshot in &burndown.snapshots {
                if let Ok(day) = snapshot.day.parse::<Date>() {
                    let offset = i64::from((day - start).get_days());
                    if offset >= 0 {
                        let index = offset as usize;
                        if index < labels.len() && index.is_multiple_of(step) {
                            labels[index] = Line::from(short_day(&snapshot.day).to_string());
                        }
                    }
                }
            }
            labels
        }
        None => burndown
            .snapshots
            .iter()
            .map(|snapshot| Line::from(short_day(&snapshot.day).to_string()))
            .collect(),
    };

    let mut datasets = Vec::new();
    if !ideal.is_empty() {
        datasets.push(
            Dataset::default()
                .name(tr("ideal"))
                .marker(Marker::Braille)
                .graph_type(GraphType::Line)
                .style(Style::default().fg(muted_text()))
                .data(&ideal),
        );
    }
    datasets.push(
        Dataset::default()
            .name(tr("scope"))
            .marker(Marker::Braille)
            .graph_type(GraphType::Line)
            .style(Style::default().fg(Color::Yellow))
            .data(&scope),
    );
    datasets.push(
        Dataset::default()
            .name(tr("remaining"))
            .marker(Marker::Dot)
            .graph_type(GraphType::Line)
            .style(Style::default().fg(accent()))
            .data(&data),
    );
    datasets.push(
        Dataset::default()
            .marker(Marker::Dot)
            .graph_type(GraphType::Scatter)
            .style(Style::default().fg(accent()))
            .data(&data),
    );
    let chart = Chart::new(datasets)
        .x_axis(Axis::default().bounds([0.0, max_x]).labels(x_labels))
        .y_axis(
            Axis::default()
                .bounds([0.0, max_y])
                .labels(vec![Line::from("0"), Line::from(format!("{max_y:.0}"))]),
        )
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(tr("Remaining")),
        );
    frame.render_widget(chart, chunks[1]);
}

pub(super) fn draw_cfd(frame: &mut Frame, cfd: &CfdView, area: Rect) {
    let popup = centered_rect(90, 80, area);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {} · {} ", tr("Cumulative flow"), cfd.sprint.name));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    if inner.height < 6 {
        return;
    }

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(3)])
        .split(inner);

    let mut header = vec![Line::from(format!(
        "{} → {} · {}",
        cfd.sprint.starts_on, cfd.sprint.ends_on, cfd.sprint.state
    ))];
    if let Some(last) = cfd.points.last() {
        let total: u32 = last.counts.iter().map(|(_, count)| *count).sum();
        header.push(Line::from(format!("{} {total}", tr("Items"))));
    }
    frame.render_widget(Paragraph::new(header), chunks[0]);

    if cfd.points.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::from(tr(
                "No status history yet. Items appear once they are in the sprint.",
            )))
            .block(Block::default().borders(Borders::ALL))
            .wrap(Wrap { trim: true }),
            chunks[1],
        );
        return;
    }

    let max_x = (cfd.points.len().saturating_sub(1)).max(1) as f64;
    let max_y = cfd
        .points
        .iter()
        .flat_map(|point| point.counts.iter().map(|(_, count)| *count))
        .max()
        .unwrap_or(0)
        .max(1) as f64;
    let series: Vec<Vec<(f64, f64)>> = Status::BOARD
        .iter()
        .map(|status| {
            cfd.points
                .iter()
                .enumerate()
                .map(|(index, point)| {
                    let count = point
                        .counts
                        .iter()
                        .find(|(candidate, _)| candidate == status)
                        .map(|(_, count)| *count)
                        .unwrap_or(0);
                    (index as f64, f64::from(count))
                })
                .collect()
        })
        .collect();
    let step = cfd.points.len().div_ceil(14);
    let x_labels: Vec<Line<'static>> = cfd
        .points
        .iter()
        .enumerate()
        .map(|(index, point)| {
            if index.is_multiple_of(step) {
                Line::from(short_day(&point.day).to_string())
            } else {
                Line::from("")
            }
        })
        .collect();
    let datasets = Status::BOARD
        .iter()
        .zip(&series)
        .map(|(status, data)| {
            Dataset::default()
                .name(tr(status.label()))
                .marker(Marker::Dot)
                .graph_type(GraphType::Line)
                .style(Style::default().fg(status_color(*status)))
                .data(data.as_slice())
        })
        .collect::<Vec<_>>();
    let chart = Chart::new(datasets)
        .x_axis(Axis::default().bounds([0.0, max_x]).labels(x_labels))
        .y_axis(
            Axis::default()
                .bounds([0.0, max_y])
                .labels(vec![Line::from("0"), Line::from(format!("{max_y:.0}"))]),
        )
        .block(Block::default().borders(Borders::ALL).title(tr("Items")));
    frame.render_widget(chart, chunks[1]);
}

pub(super) fn draw_swimlane(frame: &mut Frame, lane: &SwimlaneView, area: Rect) {
    let popup = centered_rect(95, 85, area);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(
            " {} · {} ",
            tr("Swimlanes"),
            tr(lane.group_by.label())
        ));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    if inner.width < 24 || inner.height < 3 {
        return;
    }

    let groups = swimlane_groups(&lane.items, lane.group_by);
    if groups.is_empty() {
        frame.render_widget(Paragraph::new(tr("No items to show.")), inner);
        return;
    }

    // Column geometry: a label column, six status columns, and `" │ "`
    // between every pair, so lanes stay aligned however long the keys are.
    let label_width = 16.min(inner.width.saturating_sub(24) as usize);
    let separators = Status::BOARD.len() * 3;
    let column_width =
        (inner.width as usize).saturating_sub(label_width + separators) / Status::BOARD.len();
    if column_width < 4 {
        frame.render_widget(Paragraph::new(tr("Swimlanes need a wider window.")), inner);
        return;
    }

    let header = format!(
        "{} │ {}",
        fit_width("", label_width),
        Status::BOARD
            .iter()
            .map(|status| fit_width(tr(status.label()), column_width))
            .collect::<Vec<_>>()
            .join(" │ ")
    );
    let rule = std::iter::once("─".repeat(label_width))
        .chain(Status::BOARD.iter().map(|_| "─".repeat(column_width)))
        .collect::<Vec<_>>()
        .join("─┼─");

    let max_rows = (inner.height as usize).saturating_sub(2) / 2;
    let mut body = Vec::new();
    for (name, buckets) in groups.iter().take(max_rows) {
        let total: usize = buckets.iter().map(Vec::len).sum();
        let mut cells = Vec::with_capacity(Status::BOARD.len());
        for bucket in buckets {
            let keys: Vec<&str> = bucket.iter().map(|item| item.key.as_str()).collect();
            cells.push(fit_width(&fit_keys(&keys, column_width), column_width));
        }
        body.push(format!(
            "{} │ {}",
            fit_lane(name, total, label_width),
            cells.join(" │ ")
        ));
    }
    if groups.len() > max_rows && max_rows > 0 {
        body.pop();
        body.push(format!(
            "{} │ … +{} lanes",
            fit_width("…", label_width),
            groups.len() - body.len()
        ));
    }

    let mut lines = vec![
        Line::from(Span::styled(
            header,
            Style::default().add_modifier(Modifier::BOLD),
        )),
        Line::from(rule.clone()),
    ];
    for row in body {
        lines.push(Line::from(row));
        lines.push(Line::from(rule.clone()));
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

/// `text` in exactly `width` terminal columns. One that is cut ends in `…`.
fn fit_width(text: &str, width: usize) -> String {
    let line = fit_line(Line::from(text.to_string()), width);
    let padding = width.saturating_sub(line.width());
    format!("{line}{}", " ".repeat(padding))
}

/// As many whole `keys` as fit in `width` terminal columns, and `+N` for the
/// rest. A key that is cut would look like that of another item.
fn fit_keys(keys: &[&str], width: usize) -> String {
    // A key takes at least one column, so more than `width` never fit.
    (0..=keys.len().min(width))
        .rev()
        .map(|shown| {
            let rest = keys.len() - shown;
            let rest = (rest > 0).then(|| format!("+{rest}"));
            let mut parts = keys[..shown].to_vec();
            parts.extend(rest.as_deref());
            parts.join(" ")
        })
        .find(|cell| Span::raw(cell).width() <= width)
        // Not even the number fits: `fit_width` marks it as cut.
        .unwrap_or_else(|| format!("+{}", keys.len()))
}

/// The name of a lane and its number of items. Only the name is cut.
fn fit_lane(name: &str, total: usize, width: usize) -> String {
    let total = format!(" ({total})");
    let name = fit_line(
        Line::from(name.to_string()),
        width.saturating_sub(total.len()),
    );
    fit_width(&format!("{name}{total}"), width)
}

fn swimlane_groups(items: &[Item], group_by: SwimlaneGroup) -> Vec<(String, Vec<Vec<&Item>>)> {
    use std::collections::BTreeMap;

    let mut grouped: BTreeMap<String, Vec<Vec<&Item>>> = BTreeMap::new();
    for item in items {
        if item.archived_at.is_some() || !Status::BOARD.contains(&item.status) {
            continue;
        }
        let keys: Vec<String> = match group_by {
            SwimlaneGroup::Kind => vec![item.kind.as_str().to_string()],
            SwimlaneGroup::Label => {
                if item.labels.is_empty() {
                    vec![tr("unlabeled").to_string()]
                } else {
                    item.labels.clone()
                }
            }
            SwimlaneGroup::Agent => vec![
                item.agent_name
                    .clone()
                    .unwrap_or_else(|| tr("unassigned").to_string()),
            ],
        };
        let status_index = Status::BOARD
            .iter()
            .position(|status| *status == item.status)
            .unwrap_or(0);
        for key in keys {
            grouped
                .entry(key)
                .or_insert_with(|| vec![Vec::new(); Status::BOARD.len()])[status_index]
                .push(item);
        }
    }
    grouped.into_iter().collect()
}

fn short_day(day: &str) -> &str {
    if day.len() >= 10 { &day[5..10] } else { day }
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::text::Span;

    use super::{draw_swimlane, fit_keys, fit_width};
    use crate::domain::{Item, Status};
    use crate::tui::app::{BoardView, BurndownView, CfdView, SwimlaneGroup, SwimlaneView};
    use crate::tui::ui::draw;
    use crate::tui::ui::i18n::{Locale, TEST_LOCALE};
    use crate::tui::ui::test_support::*;

    #[test]
    fn renders_burndown_chart_and_empty_state() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.burndown = Some(BurndownView {
            sprint: burndown_sprint(),
            snapshots: vec![
                crate::domain::SprintSnapshot {
                    sprint_id: 1,
                    day: "2026-12-01".to_string(),
                    remaining_points: 8,
                    done_points: 0,
                },
                crate::domain::SprintSnapshot {
                    sprint_id: 1,
                    day: "2026-12-02".to_string(),
                    remaining_points: 3,
                    done_points: 5,
                },
            ],
        });
        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(
            contents.contains("Burndown · sprint-1"),
            "contents: {contents}"
        );
        assert!(contents.contains("12-02"), "contents: {contents}");
        assert!(contents.contains("ideal"), "contents: {contents}");

        view.burndown = Some(BurndownView {
            sprint: burndown_sprint(),
            snapshots: Vec::new(),
        });
        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(
            contents.contains("No snapshots recorded"),
            "contents: {contents}"
        );
    }

    #[test]
    fn renders_cfd_chart_and_empty_state() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.cfd = Some(CfdView {
            sprint: burndown_sprint(),
            points: vec![crate::domain::CfdPoint {
                day: "2026-12-01".to_string(),
                counts: vec![
                    (Status::Backlog, 2),
                    (Status::Ready, 0),
                    (Status::InProgress, 1),
                    (Status::Blocked, 0),
                    (Status::Review, 0),
                    (Status::Done, 0),
                ],
            }],
        });
        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(
            contents.contains("Cumulative flow · sprint-1"),
            "contents: {contents}"
        );
        assert!(contents.contains("12-01"), "contents: {contents}");

        view.cfd = Some(CfdView {
            sprint: burndown_sprint(),
            points: Vec::new(),
        });
        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(
            contents.contains("No status history yet"),
            "contents: {contents}"
        );
    }

    #[test]
    fn renders_swimlane_groups_and_cycles() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.swimlane = Some(SwimlaneView {
            items: view.items.clone(),
            group_by: SwimlaneGroup::Kind,
        });
        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(
            contents.contains("Swimlanes · by kind"),
            "contents: {contents}"
        );
        assert!(contents.contains("task (1)"), "contents: {contents}");
        assert!(contents.contains("S-1"), "contents: {contents}");
        assert!(contents.contains('│'), "contents: {contents}");
        assert!(contents.contains("─┼─"), "contents: {contents}");

        if let Some(lane) = view.swimlane.as_mut() {
            lane.group_by = SwimlaneGroup::Agent;
        }
        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(
            contents.contains("Swimlanes · by agent"),
            "contents: {contents}"
        );
        assert!(contents.contains("claude (1)"), "contents: {contents}");
    }

    /// Items `S-<number>` with the given label, all in Ready.
    fn labelled(label: &str, numbers: impl IntoIterator<Item = i64>) -> Vec<Item> {
        let ready = sample_view().items.remove(0);
        let item = |number| Item {
            id: number,
            key: format!("S-{number}"),
            labels: vec![label.to_string()],
            ..ready.clone()
        };
        numbers.into_iter().map(item).collect()
    }

    /// The header and the lanes by label on a screen of `width` columns: the
    /// text of each column, without the padding. Fails unless all are aligned.
    fn swimlane_rows(width: u16, items: Vec<Item>) -> Vec<Vec<String>> {
        let lane = SwimlaneView {
            items,
            group_by: SwimlaneGroup::Label,
        };
        let cells = screen_cells(width, 40, |frame| draw_swimlane(frame, &lane, frame.area()));
        let mut borders: Option<Vec<usize>> = None;
        let mut rows = Vec::new();
        for row in &cells {
            let at: Vec<usize> = (0..row.len()).filter(|x| row[*x] == "│").collect();
            // Two borders are the popup alone: a rule or an empty row.
            if at.len() <= 2 {
                continue;
            }
            assert_eq!(*borders.get_or_insert_with(|| at.clone()), at, "{row:?}");
            let column = |pair: &[usize]| row[pair[0] + 1..pair[1]].concat().trim().to_string();
            rows.push(at.windows(2).map(column).collect());
        }
        assert_eq!(borders.expect("rows").len(), Status::BOARD.len() + 2);
        rows
    }

    #[test]
    fn swimlane_cells_show_whole_keys_and_count_the_rest() {
        for (width, expected) in [
            (
                120,
                [
                    "S-20 S-21 +3",
                    "S-20 S-21 +1",
                    "S-20 S-21",
                    "S-1 S-2",
                    "S-7",
                ],
            ),
            (80, ["+5", "+3", "+2", "S-1 +1", "S-7"]),
        ] {
            let mut items = labelled("a", 20..25);
            items.extend(labelled("b", 20..23));
            items.extend(labelled("c", 20..22));
            items.extend(labelled("d", 1..3));
            items.extend(labelled("e", 7..8));
            let rows = swimlane_rows(width, items);
            let ready: Vec<&str> = rows[1..].iter().map(|row| row[2].as_str()).collect();
            assert_eq!(ready, expected, "{width}");
        }
    }

    #[test]
    fn a_swimlane_cell_never_cuts_a_key() {
        for count in 0..=120 {
            let keys: Vec<String> = (95..95 + count).map(|key| format!("S-{key}")).collect();
            let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
            for width in 4..=40 {
                let cell = fit_keys(&keys, width);
                assert!(cell.len() <= width, "{width}: {cell}");
                let shown: Vec<&str> = cell.split_whitespace().collect();
                let (rest, shown) = match shown.split_last() {
                    Some((last, shown)) if last.starts_with('+') => (*last, shown),
                    _ => ("+0", shown.as_slice()),
                };
                assert_eq!(shown, &keys[..shown.len()], "{width}: {cell}");
                let hidden = keys.len() - shown.len();
                assert_eq!(rest, format!("+{hidden}"), "{width}: {cell}");
            }
        }
        // A number that does not fit either is marked as cut.
        assert_eq!(fit_width(&fit_keys(&["S-1"; 1000], 4), 4), "+10…");
    }

    #[test]
    fn a_long_lane_name_is_cut_before_its_count() {
        for locale in [Locale::En, Locale::Zh] {
            TEST_LOCALE.set(Some(locale));
            for width in [80, 120] {
                let mut items = labelled("api", 1..2);
                items.extend(labelled("payments-and-invoices", 1..13));
                items.extend(labelled("⚠️ 上线之前需要人工确认", 1..3));
                items.extend(labelled("前端", 1..3));
                items.extend(labelled("支付渠道与退款流程", 1..3));
                items.extend(labelled("支付渠道与退款通知", 1..101));
                let rows = swimlane_rows(width, items);
                let mut names: Vec<&str> = rows[1..].iter().map(|row| row[0].as_str()).collect();
                names.sort_unstable();
                let mut expected = [
                    "api (1)",
                    "payments-a… (12)",
                    "⚠️ 上线之前… (2)",
                    "前端 (2)",
                    "支付渠道与… (2)",
                    "支付渠道… (100)",
                ];
                expected.sort_unstable();
                assert_eq!(names, expected, "{width}");
                for name in names {
                    assert!(Span::raw(name).width() <= 16, "{name}");
                }
            }
        }
    }

    #[test]
    fn renders_empty_swimlane() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let view = BoardView {
            swimlane: Some(SwimlaneView {
                items: Vec::new(),
                group_by: SwimlaneGroup::Kind,
            }),
            ..BoardView::default()
        };
        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(
            contents.contains("No items to show"),
            "contents: {contents}"
        );
    }
}
