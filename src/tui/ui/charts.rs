//! Burndown, cumulative flow and swimlane overlays.

use jiff::civil::Date;
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::symbols::Marker;
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Axis, Block, BorderType, Borders, Chart, Dataset, Fill, GraphType, Paragraph,
};

use super::i18n::{fill, tr};
use super::theme::{accent, muted_border, muted_text, status_color, yellow};
use super::wrap::wrapped;
use super::{centered_rect, clear_popup, fit_count, fit_line, padded};
use crate::domain::{CfdPoint, Item, SprintSnapshot, Status};
use crate::tui::app::{BoardColumn, BurndownView, CfdView, SwimlaneGroup, SwimlaneView};

pub(super) fn draw_burndown(frame: &mut Frame, burndown: &BurndownView, area: Rect) {
    let popup = centered_rect(90, 80, area);
    clear_popup(frame, popup);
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
        burndown.sprint.starts_on,
        burndown.sprint.ends_on,
        tr(burndown.sprint.state.as_str())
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
        let text =
            "No snapshots recorded. Run `herdr-scrum report snapshot` while the sprint is active.";
        draw_no_chart(frame, tr(text), chunks[1]);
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
            .style(Style::default().fg(yellow()))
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

/// Why there is no chart, in the place of it.
fn draw_no_chart(frame: &mut Frame, text: &'static str, area: Rect) {
    let block = Block::bordered();
    let width = usize::from(block.inner(area).width);
    let text = Paragraph::new(wrapped([Line::from(text)], width));
    frame.render_widget(text.block(block), area);
}

/// The statuses of the cumulative flow from the bottom up, and what fills the
/// band of each. Colour alone does not tell them apart: many terminals show
/// Backlog and Ready in almost the same one, and any two bands can meet when
/// those between them are empty.
const CFD_BANDS: [(Status, &str); Status::BOARD.len()] = [
    (Status::Done, "█"),
    (Status::Review, "▒"),
    (Status::Blocked, "╳"),
    (Status::InProgress, "▓"),
    (Status::Ready, "▚"),
    (Status::Backlog, "░"),
];

/// One number for each of [`CFD_BANDS`], in that order.
type Bands<T> = [T; CFD_BANDS.len()];

pub(super) fn draw_cfd(frame: &mut Frame, cfd: &CfdView, area: Rect) {
    let popup = centered_rect(90, 80, area);
    clear_popup(frame, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {} · {} ", tr("Cumulative flow"), cfd.sprint.name));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    if inner.height < 6 {
        return;
    }

    let [header, body] = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(inner);
    frame.render_widget(
        Paragraph::new(format!(
            "{} → {} · {}",
            cfd.sprint.starts_on,
            cfd.sprint.ends_on,
            tr(cfd.sprint.state.as_str())
        )),
        header,
    );

    let Some(last) = cfd.points.last() else {
        let text = "No status history yet. Items appear once they are in the sprint.";
        draw_no_chart(frame, tr(text), body);
        return;
    };

    // Beside the chart, never over it: its right end has the latest days.
    let legend = cfd_legend(last);
    let legend_width = legend.iter().map(Line::width).max().unwrap_or(0) as u16;
    let [chart, side] = Layout::horizontal([Constraint::Min(0), Constraint::Length(legend_width)])
        .spacing(2)
        .areas(body);
    draw_cfd_chart(frame, &cfd.points, chart);
    frame.render_widget(Paragraph::new(legend), side);
}

/// What the bands mean, in the order in which they are stacked, with the counts
/// of the latest day and their total.
fn cfd_legend(last: &CfdPoint) -> Vec<Line<'static>> {
    let total = stacked(last)[CFD_BANDS.len() - 1];
    let mut rows = vec![(
        None,
        format!("{} {}", short_day(&last.day), tr("Items")),
        total,
    )];
    for (status, fill) in CFD_BANDS.iter().rev() {
        let swatch = Span::styled(*fill, status_color(*status));
        rows.push((
            Some(swatch),
            tr(status.label()).to_string(),
            count_on(last, *status),
        ));
    }
    // A swatch and the blank behind it take two columns.
    let width = |swatch: &Option<Span>| if swatch.is_some() { 2 } else { 0 };
    let label_width = rows
        .iter()
        .map(|(swatch, label, _)| width(swatch) + Span::raw(label).width())
        .max()
        .unwrap_or(0);
    let digits = total.to_string().len();
    rows.into_iter()
        .map(|(swatch, label, count)| {
            let label = fit_width(&label, label_width - width(&swatch));
            let mut spans = Vec::new();
            if let Some(swatch) = swatch {
                spans.extend([swatch, Span::raw(" ")]);
            }
            spans.push(Span::raw(format!("{label} {count:>digits$}")));
            Line::from(spans)
        })
        .collect()
}

/// Every day as a column of stacked bands. Days take the same width, so that a
/// single one fills the chart.
fn draw_cfd_chart(frame: &mut Frame, points: &[CfdPoint], area: Rect) {
    let tops: Vec<Bands<u32>> = points.iter().map(stacked).collect();
    let max = tops
        .iter()
        .map(|tops| tops[CFD_BANDS.len() - 1])
        .max()
        .unwrap_or(0);
    let max_label = max.to_string();

    let [labels, rest] = Layout::horizontal([
        Constraint::Length(max_label.len() as u16),
        Constraint::Min(0),
    ])
    .areas(area);
    let [framed, days_row] =
        Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(rest);
    let axes = Block::default()
        .borders(Borders::LEFT | Borders::BOTTOM)
        .border_style(Style::default().fg(muted_border()));
    let plot = axes.inner(framed);
    frame.render_widget(axes, framed);
    if plot.is_empty() {
        return;
    }

    let rows = cfd_rows(max, plot.height);
    let mut y_label = |text: String, y: u16| {
        let label = Paragraph::new(text)
            .right_aligned()
            .style(Style::default().fg(muted_text()));
        frame.render_widget(label, Rect::new(labels.x, y, labels.width, 1));
    };
    y_label("0".to_string(), plot.bottom());
    if max > 0 {
        y_label(max_label, plot.bottom() - rows);
    }

    let width = usize::from(plot.width);
    let left = |day: usize| (day * width / points.len()) as u16;
    for (day, tops) in tops.iter().enumerate() {
        let mut y = plot.bottom();
        for ((status, fill), height) in CFD_BANDS.iter().zip(band_heights(tops, max, rows)) {
            y -= height;
            frame.render_widget(
                Fill::new(*fill).style(status_color(*status)),
                Rect::new(plot.x + left(day), y, left(day + 1) - left(day), height),
            );
        }
    }

    // From the right, so that the latest day always has its date.
    let mut free = plot.width;
    for (day, point) in points.iter().enumerate().rev() {
        let label = Line::from(short_day(&point.day)).style(Style::default().fg(muted_text()));
        let label_width = label.width() as u16;
        let Some(last_start) = plot.width.checked_sub(label_width) else {
            break;
        };
        let middle = (left(day) + left(day + 1)).saturating_sub(1) / 2;
        let start = middle.saturating_sub(label_width / 2).min(last_start);
        if start + label_width > free {
            continue;
        }
        frame.render_widget(label, Rect::new(plot.x + start, days_row.y, label_width, 1));
        frame.render_widget(
            Fill::new("┬").style(muted_border()),
            Rect::new(plot.x + middle, plot.bottom(), 1, 1),
        );
        // At least one blank between two dates.
        free = start.saturating_sub(1);
    }
}

fn count_on(point: &CfdPoint, status: Status) -> u32 {
    let counts = point.counts.iter();
    counts
        .filter(|(candidate, _)| *candidate == status)
        .map(|(_, count)| *count)
        .sum()
}

/// Where each band of a day ends, in items: those in its status and in all
/// below it. The last one is the total of the day.
fn stacked(point: &CfdPoint) -> Bands<u32> {
    let mut top = 0;
    CFD_BANDS.map(|(status, _)| {
        top += count_on(point, status);
        top
    })
}

/// How many of the `height` rows of the chart `max` items take. If there are
/// enough, every item gets the same number, so that equal counts look equal.
fn cfd_rows(max: u32, height: u16) -> u16 {
    match u16::try_from(max) {
        Ok(max) if (1..=height).contains(&max) => height / max * max,
        _ => height,
    }
}

/// The rows that each band of a day takes if `max` items take `rows`. They add
/// up to the total of the day. When there are more items than rows, a small
/// band would vanish between two others; it gets a row of the tallest one.
fn band_heights(tops: &Bands<u32>, max: u32, rows: u16) -> Bands<u16> {
    let row = |items: u32| match items {
        0 => 0,
        _ => (f64::from(items) * f64::from(rows) / f64::from(max))
            .round()
            .max(1.0) as u16,
    };
    let (mut heights, mut squeezed) = ([0; CFD_BANDS.len()], Vec::new());
    let mut below = 0;
    for (band, top) in tops.iter().enumerate() {
        heights[band] = row(*top) - row(below);
        if *top > below && heights[band] == 0 {
            squeezed.push(band);
        }
        below = *top;
    }
    for band in squeezed {
        if let Some(tallest) = heights.iter_mut().max().filter(|height| **height > 1) {
            *tallest -= 1;
            heights[band] = 1;
        }
    }
    heights
}

pub(super) fn draw_swimlane(frame: &mut Frame, lane: &SwimlaneView, area: Rect) {
    let popup = centered_rect(95, 85, area);
    clear_popup(frame, popup);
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
            fit_width(&fit_count(name, total, label_width), label_width),
            cells.join(" │ ")
        ));
    }
    if groups.len() > max_rows && max_rows > 0 {
        body.pop();
        body.push(format!(
            "{} │ {}",
            fit_width("…", label_width),
            fill("… +{} lanes", &[(groups.len() - body.len()).to_string()])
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
    padded(&line.to_string(), width)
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

fn swimlane_groups(items: &[Item], group_by: SwimlaneGroup) -> Vec<(String, Vec<Vec<&Item>>)> {
    use std::collections::BTreeMap;

    let mut grouped: BTreeMap<String, Vec<Vec<&Item>>> = BTreeMap::new();
    for item in items {
        if item.archived_at.is_some() || !Status::BOARD.contains(&item.status) {
            continue;
        }
        let keys: Vec<String> = match group_by {
            SwimlaneGroup::Kind => vec![tr(item.kind.as_str()).to_string()],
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
    // A narrow cell has room for the first keys only, so the order matters here too.
    for buckets in grouped.values_mut() {
        for (status, bucket) in Status::BOARD.into_iter().zip(buckets) {
            BoardColumn::Status(status).sort(bucket);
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
    use ratatui::layout::Rect;
    use ratatui::text::Span;

    use super::{CFD_BANDS, band_heights, draw_cfd, draw_swimlane, fit_keys, fit_width, stacked};
    use crate::domain::{CfdPoint, Item, Status};
    use crate::tui::app::{BoardView, BurndownView, CfdView, SwimlaneGroup, SwimlaneView};
    use crate::tui::ui::draw;
    use crate::tui::ui::i18n::{Locale, TEST_LOCALE, tr};
    use crate::tui::ui::test_support::*;
    use crate::tui::ui::theme::status_color;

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

    /// The days from 2026-12-01 on, each with its counts in the order of
    /// `Status::BOARD`.
    fn cfd_view(days: &[[u32; 6]]) -> CfdView {
        let point = |(day, counts): (usize, &[u32; 6])| CfdPoint {
            day: format!("2026-12-{:02}", day + 1),
            counts: Status::BOARD.into_iter().zip(*counts).collect(),
        };
        CfdView {
            sprint: burndown_sprint(),
            points: days.iter().enumerate().map(point).collect(),
        }
    }

    /// The cumulative flow alone on a screen, above the row of the footer.
    fn cfd_terminal(width: u16, height: u16, cfd: &CfdView) -> Terminal<TestBackend> {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
        let area = Rect::new(0, 0, width, height - 1);
        terminal
            .draw(|frame| draw_cfd(frame, cfd, area))
            .expect("draw");
        terminal
    }

    /// The columns of the plot. Each has the symbols above the axis from the
    /// bottom up, without the blanks on top.
    fn cfd_columns(cells: &[Vec<String>]) -> Vec<Vec<String>> {
        let (axis, left) = cells
            .iter()
            .enumerate()
            .find_map(|(y, row)| Some((y, row.iter().position(|cell| cell == "└")?)))
            .expect("axis");
        let line = cells[axis][left + 1..].iter();
        let width = line.take_while(|cell| ["─", "┬"].contains(&cell.as_str()));
        (left + 1..left + 1 + width.count())
            .map(|x| {
                let above = (0..axis).rev().map(|y| cells[y][x].clone());
                above
                    .take_while(|cell| CFD_BANDS.iter().any(|(_, fill)| fill == cell))
                    .collect()
            })
            .collect()
    }

    /// The rows that each of `CFD_BANDS` takes in a column. Fails unless they
    /// are stacked in that order.
    fn cfd_heights(column: &[String]) -> Vec<usize> {
        let of = |fill: &str| column.iter().filter(|cell| *cell == fill).count();
        let heights: Vec<usize> = CFD_BANDS.iter().map(|(_, fill)| of(fill)).collect();
        let bands = CFD_BANDS.iter().zip(&heights);
        let stack: String = bands.map(|((_, fill), rows)| fill.repeat(*rows)).collect();
        assert_eq!(column.concat(), stack);
        heights
    }

    #[test]
    fn the_cumulative_flow_stacks_done_at_the_bottom_and_ends_at_the_total() {
        let order = CFD_BANDS.map(|(status, _)| status);
        let mut board = Status::BOARD;
        board.reverse();
        assert_eq!(order, board);

        let days = [[3, 2, 1, 0, 0, 0], [2, 1, 2, 1, 1, 0], [0, 1, 1, 1, 2, 4]];
        let cfd = cfd_view(&days);
        let tops: Vec<_> = cfd.points.iter().map(stacked).collect();
        assert_eq!(
            tops,
            [[0, 0, 0, 1, 3, 6], [0, 1, 2, 4, 5, 7], [4, 6, 7, 8, 9, 9]]
        );

        // Nine items at most: one row for each, or three on the large screen.
        for (width, height, rows) in [(80, 24, 1), (200, 50, 3)] {
            let terminal = cfd_terminal(width, height, &cfd);
            let columns = cfd_columns(&terminal_cells(&terminal));
            assert!(columns.len() > usize::from(width) / 2, "{}", columns.len());
            let heights: Vec<_> = columns.iter().map(|column| cfd_heights(column)).collect();
            for (day, counts) in days.iter().enumerate() {
                let expected: Vec<usize> =
                    counts.iter().rev().map(|n| *n as usize * rows).collect();
                let columns = day * columns.len() / 3..(day + 1) * columns.len() / 3;
                for column in columns {
                    assert_eq!(heights[column], expected, "{width}x{height}: {column}");
                }
            }
        }
    }

    #[test]
    fn the_cumulative_flow_has_its_legend_beside_the_data() {
        // The latest day is the highest, where the legend used to be.
        let mut days = vec![[1, 1, 1, 0, 0, 0]; 13];
        days.push([12, 1, 2, 3, 4, 10]);
        let cfd = cfd_view(&days);
        for locale in [Locale::En, Locale::Zh] {
            TEST_LOCALE.set(Some(locale));
            for (width, height) in [(80, 24), (200, 50)] {
                let terminal = cfd_terminal(width, height, &cfd);
                let cells = terminal_cells(&terminal);
                let buffer = terminal.backend().buffer();
                let columns = cfd_columns(&cells);
                let left = cells.iter().find_map(|row| {
                    let axis = row.iter().position(|cell| cell == "└")?;
                    Some(axis + 1)
                });
                let right = left.expect("axis") + columns.len();

                // All 32 items of the latest day are visible up to the edge.
                let latest = cfd_heights(columns.last().expect("columns"));
                assert!(latest.iter().all(|rows| *rows > 0), "{latest:?}");
                let highest = columns.iter().map(Vec::len).max();
                assert_eq!(Some(latest.iter().sum()), highest);

                let legend: Vec<String> = cells
                    .iter()
                    .map(|row| row[right..].concat().replace('│', ""))
                    .map(|row| row.split_whitespace().collect::<Vec<_>>().join(" "))
                    .collect();
                let first = legend
                    .iter()
                    .position(|row| *row == format!("12-14 {} 32", tr("Items")))
                    .unwrap_or_else(|| panic!("{legend:#?}"));
                let bands = CFD_BANDS.iter().rev().zip([12, 1, 2, 3, 4, 10]);
                for (row, ((status, fill), count)) in (first + 1..).zip(bands) {
                    let expected = format!("{fill} {} {count}", tr(status.label()));
                    assert_eq!(legend[row], expected, "{width}x{height}");
                    let swatch = (right..usize::from(width)).find(|x| cells[row][*x] == *fill);
                    let swatch = (swatch.expect("swatch") as u16, row as u16);
                    assert_eq!(buffer[swatch].fg, status_color(*status));
                }
            }
        }
    }

    /// The colours of the statuses are the same in every theme, and each
    /// terminal shows them differently. So the filling alone has to be enough.
    #[test]
    fn no_two_bands_of_the_cumulative_flow_look_alike() {
        for (index, (status, fill)) in CFD_BANDS.iter().enumerate() {
            assert_eq!(Span::raw(*fill).width(), 1, "{fill}");
            for (other, other_fill) in &CFD_BANDS[index + 1..] {
                assert_ne!(fill, other_fill, "{status:?} {other:?}");
                assert_ne!(status_color(*status), status_color(*other));
            }
        }
        // The chart uses both, also where a band meets one that is not next to it.
        let cfd = cfd_view(&[[2, 1, 1, 1, 1, 1], [2, 0, 0, 0, 0, 2]]);
        let terminal = cfd_terminal(80, 24, &cfd);
        let mut seen = Vec::new();
        for cell in terminal.backend().buffer().content() {
            if let Some((status, _)) = CFD_BANDS.iter().find(|(_, fill)| *fill == cell.symbol()) {
                assert_eq!(cell.fg, status_color(*status));
                seen.push(*status);
            }
        }
        assert!(Status::BOARD.iter().all(|status| seen.contains(status)));
    }

    #[test]
    fn a_single_day_fills_the_cumulative_flow() {
        let cfd = cfd_view(&[[3, 0, 2, 1, 0, 1]]);
        for (width, height, rows) in [(80, 24, 2), (200, 50, 4)] {
            let cells = terminal_cells(&cfd_terminal(width, height, &cfd));
            let columns = cfd_columns(&cells);
            assert!(columns.len() > usize::from(width) / 2, "{}", columns.len());
            for column in &columns {
                let expected = [1, 0, 1, 2, 0, 3].map(|count| count * rows);
                assert_eq!(cfd_heights(column), expected, "{width}x{height}");
            }
            // Under the axis, not only in the legend.
            let axis = cells.iter().position(|row| row.concat().contains('└'));
            let dates = cells[axis.expect("axis") + 1].concat();
            assert!(dates.contains("12-01"), "{dates}");
        }
    }

    #[test]
    fn a_small_band_stays_visible_among_many_items() {
        // One blocked item between large bands, with several items per row.
        for (max, rows) in [(40, 13), (200, 13), (90, 31)] {
            for done in 0..max - 20 {
                let tops = [done, done, done + 1, done + 1, max - 9, max];
                let heights = band_heights(&tops, max, rows);
                assert_eq!(heights.iter().sum::<u16>(), rows, "{heights:?}");
                assert_eq!(heights[2], 1, "{done} of {max}: {heights:?}");
                assert_eq!([heights[1], heights[3]], [0, 0], "{heights:?}");
            }
        }
        // A day with few items is not shown as an empty one.
        assert_eq!(band_heights(&[0, 0, 0, 0, 0, 1], 200, 13)[5], 1);
    }

    #[test]
    fn the_longest_sprint_fits_and_shows_the_latest_date() {
        for days in [1, 2, 3, 14, 30, 31] {
            for (width, height) in [(20, 10), (40, 12), (80, 24), (200, 50)] {
                let cfd = cfd_view(&vec![[1, 0, 0, 0, 0, 1]; days]);
                let cells = terminal_cells(&cfd_terminal(width, height, &cfd));
                if width < 80 {
                    continue;
                }
                let columns = cfd_columns(&cells);
                assert!(columns.iter().all(|column| !column.is_empty()));
                let axis = cells.iter().position(|row| row.concat().contains('└'));
                let dates = cells[axis.expect("axis") + 1].concat().replace('│', "");
                let dates: Vec<&str> = dates.split_whitespace().collect();
                let latest = format!("12-{days:02}");
                assert_eq!(dates.last(), Some(&latest.as_str()), "{dates:?}");
                assert!(dates[1..].iter().all(|date| date.len() == 5), "{dates:?}");
            }
        }
        // Items may all have been moved away or cancelled.
        let cells = terminal_cells(&cfd_terminal(80, 24, &cfd_view(&[[0; 6]; 3])));
        assert!(cfd_columns(&cells).iter().all(Vec::is_empty));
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

    /// As in the Done column of the board; the other cells keep the order.
    #[test]
    fn a_swimlane_has_what_was_completed_last_first() {
        let mut items = labelled("a", 1..5);
        items.extend(labelled("b", 5..9));
        for (item, minute) in items.iter_mut().zip([10, 40, 20, 40, 1, 2, 3, 4]) {
            item.completed_at = Some(format!("2026-12-27T10:{minute:02}:00Z"));
            if item.id < 8 {
                item.status = Status::Done;
            }
        }
        items.extend(labelled("b", [12, 10, 11]));

        let rows = swimlane_rows(200, items);

        let cells = |status: Status| {
            let column = Status::BOARD.iter().position(|other| *other == status);
            let column = column.expect("a column") + 1;
            [rows[1][column].as_str(), rows[2][column].as_str()]
        };
        assert_eq!(cells(Status::Done), ["S-2 S-4 S-3 S-1", "S-7 S-6 S-5"]);
        assert_eq!(cells(Status::Ready), ["", "S-8 S-12 S-10 S-11"]);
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
