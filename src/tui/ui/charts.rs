//! Burndown, cumulative flow and swimlane overlays.

use jiff::ToSpan;
use jiff::civil::Date;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::canvas::{Canvas, Painter};
use ratatui::widgets::{Block, BorderType, Borders, Fill, Paragraph};

use super::i18n::{WORDING, fill, tr};
use super::theme::{muted_border, muted_text, status_color, text};
use super::wrap::wrapped;
use super::{centered_rect, clear_popup, fit_count, fit_line, keep_in_range, max_scroll, padded};
use crate::domain::{CfdPoint, Item, SprintSnapshot, SprintState, Status};
use crate::service::flow::{self, FlowStageStats};
use crate::tui::app::{BoardView, BurndownView, CfdView, FlowView, SwimlaneGroup, SwimlaneView};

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
    let [top, body] =
        Layout::vertical([Constraint::Length(header.len() as u16), Constraint::Min(3)])
            .areas(inner);
    frame.render_widget(Paragraph::new(header), top);

    let Some(last) = burndown.snapshots.last() else {
        let text =
            "No snapshots recorded. Run `herdr-scrum report snapshot` while the sprint is active.";
        draw_no_chart(frame, tr(text), body);
        return;
    };
    let Some(days) = BurndownDays::of(burndown) else {
        return;
    };

    // Never over the chart: a line can be anywhere in it.
    let curves = burndown_curves(burndown, &days);
    let entries = burndown_legend(last, &curves);
    let column = legend_column(&entries);
    let width = column.iter().map(Line::width).max().unwrap_or(0) as u16;
    let (chart, area, legend) = if body.width >= BURNDOWN_WIDTH + 2 + width {
        let [chart, side] = Layout::horizontal([Constraint::Min(0), Constraint::Length(width)])
            .spacing(2)
            .areas(body);
        (chart, side, column)
    } else {
        let rows = legend_rows(&entries, usize::from(body.width));
        let [above, chart] =
            Layout::vertical([Constraint::Length(rows.len() as u16), Constraint::Min(0)])
                .areas(body);
        (chart, above, rows)
    };
    draw_burndown_chart(frame, &curves, &days, chart);
    frame.render_widget(Paragraph::new(legend), area);
}

/// The columns that the burndown needs beside its legend. In a narrower window the
/// legend goes above it.
const BURNDOWN_WIDTH: u16 = 40;

/// The days of the burndown, counted from the first one of the sprint.
struct BurndownDays {
    start: Date,
    /// The last day of the sprint.
    end: i64,
    /// The last day of the chart: an overdue sprint goes on after its end.
    last: i64,
    /// If it is in the chart.
    today: Option<i64>,
}

impl BurndownDays {
    fn of(burndown: &BurndownView) -> Option<Self> {
        let sprint = &burndown.sprint;
        let snapshots = || {
            burndown
                .snapshots
                .iter()
                .filter_map(|it| it.day.parse().ok())
        };
        let (start, end) = sprint
            .date_range()
            .or_else(|| Some((snapshots().next()?, snapshots().next_back()?)))?;
        let offset = |day: Date| i64::from((day - start).get_days());
        let today = offset(burndown.today);
        let end = offset(end).max(0);
        let mut last = snapshots().map(offset).fold(end, i64::max);
        if sprint.state == SprintState::Active {
            last = last.max(today);
        }
        let today = (0..=last).contains(&today).then_some(today);
        Some(Self {
            start,
            end,
            last,
            today,
        })
    }

    fn offset(&self, snapshot: &SprintSnapshot) -> Option<i64> {
        let day: Date = snapshot.day.parse().ok()?;
        Some(i64::from((day - self.start).get_days())).filter(|day| *day >= 0)
    }

    /// The date of a day, without the year.
    fn label(&self, day: i64) -> String {
        let date = self.start.saturating_add(day.days());
        date.strftime("%m-%d").to_string()
    }
}

/// A line of the burndown. Colour alone does not tell it from the others: each has
/// marks or gaps of its own.
struct Curve {
    name: &'static str,
    color: Color,
    /// What marks each of its points.
    mark: Option<&'static str>,
    /// How many dots are drawn, and how many are then left out.
    dash: (usize, usize),
    /// What stands for it in the legend.
    swatch: &'static str,
    /// Days and story points.
    points: Vec<(i64, u32)>,
    /// Its value on the day of the last snapshot.
    latest: u32,
}

/// The lines from the bottom up: a later one covers those before it.
///
/// The colours mean the same as in the cumulative flow. What remains is green as work in
/// progress, not blue, which is Done there, and the scope has the colour of the total.
fn burndown_curves(burndown: &BurndownView, days: &BurndownDays) -> Vec<Curve> {
    let (sprint, snapshots) = (&burndown.sprint, &burndown.snapshots);
    let last = snapshots.last();
    let curve = |value: fn(&SprintSnapshot) -> u32| -> (Vec<(i64, u32)>, u32) {
        let points = snapshots.iter();
        let points = points.filter_map(|it| Some((days.offset(it)?, value(it))));
        (points.collect(), last.map_or(0, value))
    };
    let mut curves = Vec::new();
    let total = sprint.ideal_burndown_total(snapshots).unwrap_or(0);
    // A single day is no line.
    if total > 0 && days.end > 0 {
        let latest = last.and_then(|last| sprint.ideal_remaining(&last.day, total));
        curves.push(Curve {
            name: tr("ideal"),
            color: muted_border(),
            mark: None,
            dash: (1, 3),
            swatch: "⠄ ⠄",
            points: vec![(0, total), (days.end, 0)],
            latest: latest.unwrap_or(0.0).round() as u32,
        });
    }
    // Scope (remaining + done): a rising line is work added mid-sprint, which
    // the remaining line alone would make look like slower delivery.
    let (points, latest) = curve(|it| it.remaining_points + it.done_points);
    curves.push(Curve {
        name: tr("scope"),
        color: text().fg.unwrap_or_default(),
        mark: Some("◇"),
        dash: (3, 3),
        swatch: "⠤◇⠤",
        points,
        latest,
    });
    let (points, latest) = curve(|it| it.remaining_points);
    curves.push(Curve {
        name: tr("remaining"),
        color: status_color(Status::InProgress),
        mark: Some("●"),
        dash: (1, 0),
        swatch: "⠤●⠤",
        points,
        latest,
    });
    curves
}

/// What the lines mean, with their values on the day of the last snapshot.
fn burndown_legend(last: &SprintSnapshot, curves: &[Curve]) -> Vec<LegendEntry> {
    let title = format!("{} {}", short_day(&last.day), tr("Points"));
    let mut entries = vec![(None, title, None)];
    for curve in curves.iter().rev() {
        let swatch = Span::styled(curve.swatch, curve.color);
        entries.push((Some(swatch), curve.name.to_string(), Some(curve.latest)));
    }
    entries
}

/// Where days and points are in the chart.
struct Plot {
    area: Rect,
    days: i64,
    points: u64,
}

impl Plot {
    /// The dot for a day and points, from the top left. Braille has two by four in a
    /// cell. Points are in the middle of a row, where the numbers beside the axis are.
    fn dot(&self, day: i64, points: u64) -> (usize, usize) {
        let place = |value: f64, all: f64, dots: u16| {
            (value * f64::from(dots) / all.max(1.0)).round() as usize
        };
        let (columns, rows) = (self.area.width, self.area.height.saturating_sub(1));
        let above = self.points.saturating_sub(points);
        (
            place(
                day as f64,
                self.days as f64,
                (columns * 2).saturating_sub(1),
            ),
            place(above as f64, self.points as f64, rows * 4) + 2,
        )
    }

    /// The cell of that dot on the screen.
    fn cell(&self, day: i64, points: u64) -> (u16, u16) {
        let (x, y) = self.dot(day, points);
        (self.area.x + (x / 2) as u16, self.area.y + (y / 4) as u16)
    }

    /// The dots of a line, in their order.
    fn dots(&self, curve: &Curve) -> Vec<(usize, usize)> {
        let ends: Vec<_> = curve
            .points
            .iter()
            .map(|(day, points)| self.dot(*day, u64::from(*points)))
            .collect();
        let mut dots = Vec::new();
        for pair in ends.windows(2) {
            let ((x1, y1), (x2, y2)) = (pair[0], pair[1]);
            let steps = x1.abs_diff(x2).max(y1.abs_diff(y2)).max(1);
            let at = |from: usize, to: usize, step: usize| {
                (from * (steps - step) + to * step + steps / 2) / steps
            };
            dots.extend((0..steps).map(|step| (at(x1, x2, step), at(y1, y2, step))));
        }
        dots.extend(ends.last());
        let (drawn, left_out) = curve.dash;
        let mut place = 0..;
        dots.retain(|_| {
            place
                .next()
                .is_some_and(|it| it % (drawn + left_out) < drawn)
        });
        dots
    }
}

fn draw_burndown_chart(frame: &mut Frame, curves: &[Curve], days: &BurndownDays, area: Rect) {
    let points = curves.iter().flat_map(|curve| &curve.points);
    let max = points.map(|(_, points)| *points).max().unwrap_or(0);
    // Above the chart is a row for today, and below it are the axis and the dates.
    let above = u16::from(days.today.is_some());
    let rows = area.height.saturating_sub(above + 2);
    let (step, steps) = point_steps(max, rows);
    let top = step * u64::from(steps);
    // The numbers are the same number of rows apart.
    let rows = match rows.saturating_sub(1) / steps {
        0 => rows,
        apart => apart * steps + 1,
    };
    let [labels, rest] = Layout::horizontal([
        Constraint::Length(top.to_string().len() as u16),
        Constraint::Min(0),
    ])
    .areas(area);
    let [today_row, framed, days_row, _] = Layout::vertical([
        Constraint::Length(above),
        Constraint::Length(rows + 1),
        Constraint::Length(1),
        Constraint::Min(0),
    ])
    .areas(rest);
    let axes = Block::default()
        .borders(Borders::LEFT | Borders::BOTTOM)
        .border_style(Style::default().fg(muted_border()));
    let plot = Plot {
        area: axes.inner(framed),
        days: days.last,
        points: top,
    };
    frame.render_widget(axes, framed);
    if plot.area.is_empty() {
        return;
    }

    for points in (0..=steps).map(|index| u64::from(index) * step) {
        let (_, y) = plot.cell(0, points);
        let label = Paragraph::new(points.to_string())
            .right_aligned()
            .style(Style::default().fg(muted_text()));
        frame.render_widget(label, Rect::new(labels.x, y, labels.width, 1));
        frame.render_widget(
            Fill::new("┤").style(muted_border()),
            Rect::new(framed.x, y, 1, 1),
        );
    }

    // The last date is that of the end, also if the chart goes on after it.
    let label_width = 5;
    let dates = plot.area.width.saturating_sub(1) / (label_width + 3);
    let every = (days.last.max(1) - 1) / i64::from(dates.max(1)) + 1;
    let between = (1..days.end).filter(|day| day % every == 0);
    let mut taken: Vec<u16> = Vec::new();
    for day in [0, days.end].into_iter().chain(between) {
        let (x, _) = plot.cell(day, 0);
        let date = centered_at(x, label_width, plot.area);
        if taken
            .iter()
            .any(|other| other.abs_diff(date.x) <= label_width)
        {
            continue;
        }
        taken.push(date.x);
        let style = if day == 0 || day == days.end {
            text()
        } else {
            Style::default().fg(muted_text())
        };
        let label = Line::from(days.label(day)).style(style);
        frame.render_widget(
            label,
            Rect {
                y: days_row.y,
                ..date
            },
        );
        frame.render_widget(
            Fill::new("┬").style(muted_border()),
            Rect::new(x, plot.area.bottom(), 1, 1),
        );
    }
    if let Some(today) = days.today {
        let (x, _) = plot.cell(today, 0);
        let label = Line::from(format!("{} {}", tr("today"), days.label(today))).style(text());
        let place = centered_at(x, label.width() as u16, plot.area);
        frame.render_widget(
            label,
            Rect {
                y: today_row.y,
                ..place
            },
        );
        frame.render_widget(
            Fill::new("┊").style(muted_border()),
            Rect::new(x, plot.area.y, 1, plot.area.height),
        );
    }

    let lines = Canvas::default().paint(|context| {
        for curve in curves {
            let mut painter = Painter::from(&mut *context);
            for (x, y) in plot.dots(curve) {
                painter.paint(x, y, curve.color);
            }
            context.layer();
        }
    });
    frame.render_widget(lines, plot.area);
    for curve in curves {
        let Some(mark) = curve.mark else {
            continue;
        };
        for (day, points) in &curve.points {
            let (x, y) = plot.cell(*day, u64::from(*points));
            frame.render_widget(Fill::new(mark).style(curve.color), Rect::new(x, y, 1, 1));
        }
    }
}

/// How far the numbers beside `rows` rows are apart, and how many of them follow the 0.
/// They are whole and round, and at least one is below the top, which is not under `max`.
fn point_steps(max: u32, rows: u16) -> (u64, u16) {
    let most = (rows.saturating_sub(1) / 2).clamp(2, 6);
    let mut unit = 1;
    loop {
        for step in [unit, 2 * unit, 5 * unit] {
            let steps = u64::from(max).div_ceil(step).max(2);
            if steps <= u64::from(most) {
                return (step, steps as u16);
            }
        }
        unit *= 10;
    }
}

/// `width` columns with column `x` in the middle, or as near to it as `area` permits.
fn centered_at(x: u16, width: u16, area: Rect) -> Rect {
    let width = width.min(area.width);
    let start = x.saturating_sub(width / 2);
    let start = start.clamp(area.x, area.right() - width);
    Rect::new(start, area.y, width, 1)
}

/// What a legend says about one mark: how it looks, what it means and its number.
/// The title has no mark.
type LegendEntry = (Option<Span<'static>>, String, Option<u32>);

/// The entries below each other, with their numbers aligned.
fn legend_column(entries: &[LegendEntry]) -> Vec<Line<'static>> {
    // A swatch has a blank behind it.
    let width = |swatch: &Option<Span>| swatch.as_ref().map_or(0, |swatch| swatch.width() + 1);
    let label_width = entries
        .iter()
        .map(|(swatch, label, _)| width(swatch) + Span::raw(label).width())
        .max()
        .unwrap_or(0);
    let numbers = entries.iter().filter_map(|(_, _, number)| *number);
    let digits = numbers.max().unwrap_or(0).to_string().len();
    entries
        .iter()
        .map(|(swatch, label, number)| {
            let label = fit_width(label, label_width - width(swatch));
            let number = number.map(|number| number.to_string()).unwrap_or_default();
            legend_line(swatch, format!("{label} {number:>digits$}"))
        })
        .collect()
}

/// The entries beside each other, on as few lines of `width` columns as possible.
fn legend_rows(entries: &[LegendEntry], width: usize) -> Vec<Line<'static>> {
    let mut rows: Vec<Line> = Vec::new();
    for (swatch, label, number) in entries {
        let number = number
            .map(|number| format!(" {number}"))
            .unwrap_or_default();
        let entry = legend_line(swatch, format!("{label}{number}"));
        match rows.last_mut() {
            Some(row) if row.width() + 3 + entry.width() <= width => {
                row.spans.push(Span::raw("   "));
                row.spans.extend(entry.spans);
            }
            _ => rows.push(entry),
        }
    }
    rows
}

fn legend_line(swatch: &Option<Span<'static>>, text: String) -> Line<'static> {
    let swatch = swatch.iter().cloned();
    let mut spans: Vec<_> = swatch.flat_map(|swatch| [swatch, Span::raw(" ")]).collect();
    spans.push(Span::raw(text));
    Line::from(spans)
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
    let title = format!("{} {}", short_day(&last.day), tr("Items"));
    let mut entries = vec![(None, title, Some(stacked(last)[CFD_BANDS.len() - 1]))];
    for (status, fill) in CFD_BANDS.iter().rev() {
        let swatch = Span::styled(*fill, status_color(*status));
        let label = tr(status.label()).to_string();
        entries.push((Some(swatch), label, Some(count_on(last, *status))));
    }
    legend_column(&entries)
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

pub(super) fn draw_flow(frame: &mut Frame, flow_view: &FlowView, area: Rect) -> bool {
    let popup = centered_rect(90, 80, area);
    clear_popup(frame, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {} · {} ", tr("Flow"), flow_view.sprint.name));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    if inner.height < 4 {
        return false;
    }
    let [header, body] = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(inner);
    frame.render_widget(
        Paragraph::new(format!(
            "{} → {} · {}",
            flow_view.sprint.starts_on,
            flow_view.sprint.ends_on,
            tr(flow_view.sprint.state.as_str())
        )),
        header,
    );

    let report = &flow_view.report;
    let widths = [17, 14, 14, 20];
    let mut lines: Vec<Line<'static>> = Vec::new();
    let stage_header = || {
        flow_row(
            &[
                tr("Stage").to_string(),
                tr("Median").to_string(),
                tr("Average").to_string(),
                tr("Longest").to_string(),
            ],
            &widths,
        )
    };
    let stage_rows = |stats: &crate::service::flow::FlowSummary| {
        [
            ("Development", &stats.development),
            ("Review & rework", &stats.review),
            ("Merge & queue", &stats.merge),
            ("Total", &stats.total),
        ]
        .map(|(label, stats)| {
            flow_row(
                &[
                    tr(label).to_string(),
                    flow_minutes(stats.median_minutes),
                    flow_minutes(stats.average_minutes),
                    flow_longest(stats),
                ],
                &widths,
            )
        })
    };
    lines.push(stage_header());
    lines.extend(stage_rows(&report.summary));

    lines.push(Line::from(""));
    lines.push(Line::from(tr("By machine")));
    if report.machines.is_empty() {
        lines.push(Line::from(tr("No completed items.")));
    } else {
        for machine in &report.machines {
            let summary = &machine.summary;
            let name = machine
                .machine_alias
                .clone()
                .or_else(|| machine.machine.clone())
                .unwrap_or_else(|| "-".to_string());
            let heading = fill(
                "Machine: {} · Done: {}",
                &[name, summary.completed.to_string()],
            );
            lines.push(Line::from(heading));
            lines.push(stage_header());
            lines.extend(stage_rows(summary));
        }
    }

    let capacity = &report.merge_capacity;
    lines.push(Line::from(""));
    lines.push(Line::from(tr("Merge capacity")));
    lines.push(Line::from(fill(
        "Average gap ({} gap(s)): {}",
        &[
            capacity.gaps.to_string(),
            capacity
                .average_gap_minutes
                .map(|minutes| flow::duration(minutes.round() as i64, WORDING))
                .unwrap_or_else(|| "-".to_string()),
        ],
    )));
    lines.push(Line::from(fill(
        "Merges per hour: {}",
        &[capacity
            .merges_per_hour
            .map(|rate| format!("{rate:.1}"))
            .unwrap_or_else(|| "-".to_string())],
    )));
    lines.push(Line::from(fill(
        "Average items in progress: {}",
        &[capacity
            .average_in_progress
            .map(|count| format!("{count:.1}"))
            .unwrap_or_else(|| "-".to_string())],
    )));

    let lines = wrapped(lines, usize::from(body.width));
    let max_scroll = max_scroll(&lines, body.height);
    let offset = keep_in_range(&flow_view.scroll, max_scroll);
    frame.render_widget(Paragraph::new(lines).scroll((offset, 0)), body);
    max_scroll > 0
}

fn flow_minutes(minutes: Option<i64>) -> String {
    match minutes {
        Some(minutes) => flow::duration(minutes, WORDING),
        None => "-".to_string(),
    }
}

fn flow_longest(stats: &FlowStageStats) -> String {
    match (stats.longest_minutes, stats.longest_key.as_deref()) {
        (Some(minutes), Some(key)) => {
            format!("{} ({key})", flow::duration(minutes, WORDING))
        }
        (Some(minutes), None) => flow::duration(minutes, WORDING),
        (None, _) => "-".to_string(),
    }
}

fn flow_row(cells: &[String], widths: &[usize]) -> Line<'static> {
    let row = cells
        .iter()
        .zip(widths)
        .map(|(cell, width)| fit_width(cell, *width))
        .collect::<Vec<_>>()
        .join(" ");
    Line::from(row)
}

pub(super) fn draw_swimlane(frame: &mut Frame, view: &BoardView, lane: &SwimlaneView, area: Rect) {
    let popup = centered_rect(95, 85, area);
    clear_popup(frame, popup);
    let mut title = format!(" {} · {} ", tr("Swimlanes"), tr(lane.group_by.label()));
    if !lane.filter.is_empty() {
        title += &format!("· {} ", fill("filter: {}", &[&lane.filter]));
    }
    let room = usize::from(popup.width.saturating_sub(2));
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(fit_line(Line::from(title), room));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    if inner.width < 24 || inner.height < 3 {
        return;
    }

    let groups = swimlane_groups(&lane.items, lane.group_by, view);
    if groups.is_empty() {
        let reason = if lane.hidden > 0 {
            tr("No items here match the filter.")
        } else {
            tr("No items to show.")
        };
        frame.render_widget(Paragraph::new(reason), inner);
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

fn swimlane_groups<'a>(
    items: &'a [Item],
    group_by: SwimlaneGroup,
    view: &BoardView,
) -> Vec<(String, Vec<Vec<&'a Item>>)> {
    use std::collections::BTreeMap;

    // Without a machine comes last, where no name can get in between.
    let mut grouped: BTreeMap<(bool, String), Vec<Vec<&Item>>> = BTreeMap::new();
    for item in items {
        if !SwimlaneView::has_column_for(item) {
            continue;
        }
        let keys: Vec<String> = match group_by {
            SwimlaneGroup::Kind => vec![tr(item.kind.label()).to_string()],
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
            SwimlaneGroup::Machine => vec![
                item.machine
                    .clone()
                    .unwrap_or_else(|| tr("unassigned").to_string()),
            ],
        };
        let is_last = group_by == SwimlaneGroup::Machine && item.machine.is_none();
        let status_index = Status::BOARD
            .iter()
            .position(|status| *status == item.column())
            .unwrap_or(0);
        for key in keys {
            grouped
                .entry((is_last, key))
                .or_insert_with(|| vec![Vec::new(); Status::BOARD.len()])[status_index]
                .push(item);
        }
    }
    let groups = grouped.into_iter();
    groups
        .map(|((is_last, name), buckets)| {
            let name = if group_by == SwimlaneGroup::Machine && !is_last {
                view.display_name(&name).to_string()
            } else {
                name
            };
            (name, buckets)
        })
        .collect()
}

fn short_day(day: &str) -> &str {
    if day.len() >= 10 { &day[5..10] } else { day }
}

#[cfg(test)]
mod tests {
    use std::ops::Range;

    use jiff::ToSpan;
    use jiff::civil::Date;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::layout::Rect;
    use ratatui::text::Span;

    use super::{
        BURNDOWN_WIDTH, BurndownDays, CFD_BANDS, Plot, band_heights, burndown_curves,
        draw_burndown, draw_cfd, draw_flow, draw_swimlane, fit_keys, fit_width, point_steps,
        stacked, swimlane_groups,
    };
    use crate::domain::{CfdPoint, Item, Sprint, SprintSnapshot, SprintState, Status};
    use crate::service::flow::{
        FlowItem, FlowMachine, FlowReport, FlowStageStats, FlowSummary, MergeCapacity,
    };
    use crate::tui::app::{
        BoardView, BurndownView, CfdView, FlowView, SwimlaneGroup, SwimlaneView,
    };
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
            today: "2026-12-02".parse().expect("date"),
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
            today: "2026-12-02".parse().expect("date"),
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

    /// A sprint of `length` days from 2026-12-01 on, with what remained and was done on
    /// each day that has a snapshot. The capacity is 20 points.
    fn burndown_view(
        length: i64,
        snapshots: &[(i64, u32, u32)],
        today: i64,
        state: SprintState,
    ) -> BurndownView {
        let date = |day: i64| Date::constant(2026, 12, 1) + day.days();
        BurndownView {
            sprint: Sprint {
                ends_on: date(length - 1).to_string(),
                state,
                ..burndown_sprint()
            },
            snapshots: snapshots
                .iter()
                .map(|(day, remaining_points, done_points)| SprintSnapshot {
                    sprint_id: 1,
                    day: date(*day).to_string(),
                    remaining_points: *remaining_points,
                    done_points: *done_points,
                })
                .collect(),
            today: date(today),
        }
    }

    /// The burndown alone on a screen, above the row of the footer.
    fn burndown_cells(width: u16, height: u16, burndown: &BurndownView) -> Vec<Vec<String>> {
        let area = Rect::new(0, 0, width, height - 1);
        screen_cells(width, height, |frame| draw_burndown(frame, burndown, area))
    }

    /// The columns and rows in which the lines are, from the axes around them.
    fn burndown_plot(cells: &[Vec<String>]) -> (Range<usize>, Range<usize>) {
        let (bottom, axis) = cells
            .iter()
            .enumerate()
            .find_map(|(y, row)| Some((y, row.iter().position(|cell| cell == "└")?)))
            .expect("axis");
        let line = cells[bottom][axis + 1..].iter();
        let width = line.take_while(|cell| ["─", "┬"].contains(&cell.as_str()));
        let rows = (0..bottom).rev();
        let height = rows.take_while(|y| ["│", "┤"].contains(&cells[*y][axis].as_str()));
        let (width, height) = (width.count(), height.count());
        (axis + 1..axis + 1 + width, bottom - height..bottom)
    }

    /// The numbers beside the axis from the top down, each with its row.
    fn burndown_numbers(cells: &[Vec<String>]) -> Vec<(usize, u32)> {
        let (columns, rows) = burndown_plot(cells);
        rows.filter(|y| cells[*y][columns.start - 1] == "┤")
            .map(|y| {
                let before = cells[y][..columns.start - 1].concat();
                let number = before.rsplit(['│', ' ']).next().expect("number");
                (y, number.parse().expect("a whole number"))
            })
            .collect()
    }

    /// The dates below the axis, each with the column of its mark on the axis.
    fn burndown_dates(cells: &[Vec<String>]) -> Vec<(usize, String)> {
        let (columns, rows) = burndown_plot(cells);
        let dates = cells[rows.end + 1][columns.clone()].concat();
        let marks = columns.filter(|x| cells[rows.end][*x] == "┬");
        let dates: Vec<_> = marks
            .zip(dates.split_whitespace().map(str::to_string))
            .collect();
        assert!(dates.iter().all(|(_, date)| date.len() == 5), "{dates:?}");
        dates
    }

    #[test]
    fn the_legend_of_the_burndown_is_never_over_the_chart() {
        // The scope ends in the top right corner, where the legend used to be, and
        // what remains is at the bottom.
        let snapshots: Vec<_> = (0..14).map(|day| (day, 26 - 2 * day as u32, 34)).collect();
        let snapshots = [&[(0, 20, 0)], &snapshots[1..]].concat();
        let burndown = burndown_view(14, &snapshots, 13, SprintState::Active);
        for locale in [Locale::En, Locale::Zh] {
            TEST_LOCALE.set(Some(locale));
            for width in 40..=160 {
                for height in [24, 40] {
                    let place = format!("{locale:?} {width}x{height}");
                    let cells = burndown_cells(width, height, &burndown);
                    let (columns, rows) = burndown_plot(&cells);
                    assert!(columns.len() >= 26, "{place}");
                    let in_plot = |x: usize, y: usize| columns.contains(&x) && rows.contains(&y);

                    // Nothing but lines and marks is in the chart, and every day has both
                    // marks as soon as days have a column of their own.
                    let mut marks = [0, 0];
                    let mut outside = String::new();
                    for (y, row) in cells.iter().enumerate() {
                        for (x, cell) in row.iter().enumerate() {
                            if !in_plot(x, y) {
                                outside.push_str(cell);
                                continue;
                            }
                            marks[0] += usize::from(cell == "●");
                            marks[1] += usize::from(cell == "◇");
                            let known = [" ", "●", "◇", "┊"].contains(&cell.as_str())
                                || ("\u{2800}"..="\u{28ff}").contains(&cell.as_str());
                            assert!(known, "{place}: {cell}");
                        }
                    }
                    // On the first day nothing is done, so both are in the same place.
                    assert_eq!(marks, [14, 13], "{place}");
                    for (swatch, name, value) in [
                        ("⠤●⠤", "remaining", 0),
                        ("⠤◇⠤", "scope", 34),
                        ("⠄ ⠄", "ideal", 0),
                    ] {
                        let entry = format!("{swatch} {}", tr(name));
                        let after = outside.split_once(&entry).expect(&place).1;
                        let number = after.split_whitespace().next().expect(&place);
                        let number = number.trim_end_matches('│');
                        assert_eq!(number, value.to_string(), "{place}: {name}");
                    }
                    // Beside the chart if that leaves it enough room.
                    let row = cells.iter().position(|row| row.concat().contains("⠤●⠤"));
                    if rows.contains(&row.expect(&place)) {
                        assert!(columns.len() + 4 >= BURNDOWN_WIDTH.into(), "{place}");
                    } else {
                        assert!(width < 70, "{place}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_burndown_has_whole_numbers_at_equal_distances() {
        for rows in 0..60 {
            for max in (0..1000).chain([99_999, 100_001, u32::MAX]) {
                let (step, steps) = point_steps(max, rows);
                let top = step * u64::from(steps);
                assert!(top >= u64::from(max), "{max} in {rows}: {step} x {steps}");
                assert!(
                    (2..=6).contains(&steps),
                    "{max} in {rows}: {step} x {steps}"
                );
                // No more room above than one step, unless a number between is needed.
                assert!(steps == 2 || top - step < u64::from(max), "{max} in {rows}");
            }
        }
        for (remaining, done) in [(0, 0), (1, 0), (3, 1), (18, 5), (90, 41), (900, 77)] {
            let snapshots = [(0, remaining, done), (4, remaining / 2, done)];
            let mut burndown = burndown_view(14, &snapshots, 4, SprintState::Active);
            burndown.sprint.capacity_points = None;
            for (width, height) in [(80, 24), (100, 30), (160, 50)] {
                let place = format!("{remaining} {width}x{height}");
                let cells = burndown_cells(width, height, &burndown);
                let numbers = burndown_numbers(&cells);
                assert!(numbers.len() >= 3, "{place}: {numbers:?}");
                assert_eq!(numbers.last().map(|(_, number)| *number), Some(0));
                let (y, top) = numbers[0];
                assert!(top >= remaining + done, "{place}: {numbers:?}");
                let (rows, step) = (numbers[1].0 - y, top - numbers[1].1);
                for pair in numbers.windows(2) {
                    assert_eq!(pair[1].0 - pair[0].0, rows, "{place}: {numbers:?}");
                    assert_eq!(pair[0].1 - pair[1].1, step, "{place}: {numbers:?}");
                }
            }
        }
    }

    #[test]
    fn a_point_of_the_burndown_is_beside_its_number() {
        let snapshots = [(0, 20, 0), (3, 15, 5), (6, 10, 10), (9, 5, 15), (13, 0, 20)];
        let burndown = burndown_view(14, &snapshots, 13, SprintState::Active);
        for (width, height) in [(80, 30), (120, 40), (160, 50)] {
            let cells = burndown_cells(width, height, &burndown);
            let (columns, rows) = burndown_plot(&cells);
            let numbers = burndown_numbers(&cells);
            let shown: Vec<u32> = numbers.iter().map(|(_, number)| *number).collect();
            assert_eq!(shown, [20, 15, 10, 5, 0], "{width}x{height}");
            let marks: Vec<_> = columns
                .clone()
                .flat_map(|x| rows.clone().map(move |y| (x, y)))
                .filter(|(x, y)| cells[*y][*x] == "●")
                .collect();
            let at: Vec<usize> = marks.iter().map(|(_, y)| *y).collect();
            let expected: Vec<usize> = numbers.iter().map(|(y, _)| *y).collect();
            assert_eq!(at, expected, "{width}x{height}");
            assert_eq!(marks[0].0, columns.start);
            assert_eq!(marks[4].0, columns.end - 1);
        }
    }

    #[test]
    fn the_burndown_shows_the_start_the_end_and_today() {
        for locale in [Locale::En, Locale::Zh] {
            TEST_LOCALE.set(Some(locale));
            for length in [2, 3, 7, 14, 30, 31] {
                for today in [0, 1, length / 2, length - 1] {
                    let snapshots = [(0, 20, 0), (today.max(1), 8, 12)];
                    let burndown = burndown_view(length, &snapshots, today, SprintState::Active);
                    for width in (80..=160).step_by(5) {
                        let place = format!("{locale:?} {length} days, {today}, {width}");
                        let cells = burndown_cells(width, 30, &burndown);
                        let (columns, rows) = burndown_plot(&cells);
                        let dates = burndown_dates(&cells);
                        let (first, last) = (&dates[0], &dates[dates.len() - 1]);
                        assert_eq!(first, &(columns.start, "12-01".to_string()), "{place}");
                        let end = (columns.end - 1, format!("12-{length:02}"));
                        assert_eq!(last, &end, "{place}");

                        // A line from the label down to the axis, except where a mark is.
                        let above = cells[rows.start - 1][columns.clone()].concat();
                        let label = format!("{} 12-{:02}", tr("today"), today + 1);
                        assert_eq!(above.trim(), label, "{place}");
                        let on_line: Vec<usize> = columns
                            .clone()
                            .filter(|x| rows.clone().any(|y| cells[y][*x] == "┊"))
                            .collect();
                        let of_all = (columns.len() - 1) as f64 / (length - 1) as f64;
                        let expected = columns.start as f64 + today as f64 * of_all;
                        assert_eq!(on_line.len(), 1, "{place}: {on_line:?}");
                        assert!((on_line[0] as f64 - expected).abs() <= 1.0, "{place}");
                    }
                }
            }
        }
    }

    #[test]
    fn an_overdue_burndown_goes_on_after_the_end_of_the_sprint() {
        let snapshots = [(0, 20, 0), (13, 8, 12), (17, 2, 18)];
        let mut burndown = burndown_view(14, &snapshots, 18, SprintState::Active);
        let marks = |cells: &[Vec<String>]| -> Vec<usize> {
            let (columns, rows) = burndown_plot(cells);
            let marked = |x: &usize| rows.clone().any(|y| cells[y][*x] == "●");
            columns.filter(marked).collect()
        };
        let cells = burndown_cells(100, 30, &burndown);
        let dates = burndown_dates(&cells);
        let (end, date) = dates.last().expect("dates");
        assert_eq!(date, "12-14");
        let marked = marks(&cells);
        assert_eq!((marked.len(), marked[1]), (3, *end));
        let screen = cells.concat().concat();
        assert!(screen.contains("today 12-19"), "{screen}");

        // Once it is closed, only what was recorded matters.
        burndown.sprint.state = SprintState::Closed;
        let cells = burndown_cells(100, 30, &burndown);
        assert_eq!(
            marks(&cells).last(),
            Some(&(burndown_plot(&cells).0.end - 1))
        );
        let screen = cells.concat().concat();
        assert!(!screen.contains("today"), "{screen}");
    }

    #[test]
    fn no_two_lines_of_the_burndown_look_alike() {
        let snapshots = [(0, 20, 4), (6, 9, 17)];
        let burndown = burndown_view(14, &snapshots, 6, SprintState::Active);
        let days = BurndownDays::of(&burndown).expect("days");
        let curves = burndown_curves(&burndown, &days);
        assert_eq!(curves.len(), 3);
        let plot = Plot {
            area: Rect::new(0, 0, 40, 11),
            days: days.last,
            points: 30,
        };
        for (index, curve) in curves.iter().enumerate() {
            // Without the marks, the share of the dots still tells them apart.
            let steps = curve.points.windows(2).map(|pair| {
                let from = plot.dot(pair[0].0, pair[0].1.into());
                let to = plot.dot(pair[1].0, pair[1].1.into());
                from.0.abs_diff(to.0).max(from.1.abs_diff(to.1))
            });
            let all = steps.sum::<usize>() + 1;
            let (drawn, left_out) = curve.dash;
            let expected = all * drawn / (drawn + left_out);
            assert!(
                plot.dots(curve).len().abs_diff(expected) <= drawn,
                "{index}"
            );
            assert_eq!(Span::raw(curve.swatch).width(), 3);
            assert_eq!(
                curve.mark.is_some_and(|it| curve.swatch.contains(it)),
                index > 0
            );
            for other in &curves[index + 1..] {
                assert_ne!(curve.mark, other.mark);
                assert_ne!(curve.dash, other.dash);
                assert_ne!(curve.swatch, other.swatch);
                assert_ne!(curve.color, other.color);
            }
        }
    }

    #[test]
    fn a_burndown_in_a_tiny_window_or_of_a_single_day_is_drawn() {
        let overdue = burndown_view(1, &[(0, 5, 0), (400, 2, 3)], 500, SprintState::Active);
        let single = burndown_view(1, &[(0, 5, 0)], 0, SprintState::Active);
        // From before the sprint, whose start was moved.
        let early = burndown_view(14, &[(-3, 9, 0), (2, 5, 0)], -1, SprintState::Planned);
        for burndown in [&overdue, &single, &early] {
            for width in [1, 2, 3, 5, 8, 12, 17, 24, 38, 59] {
                for height in 2..30 {
                    burndown_cells(width, height, burndown);
                }
            }
        }
        let cells = burndown_cells(80, 24, &single);
        assert_eq!(
            burndown_dates(&cells),
            [(burndown_plot(&cells).0.start, "12-01".into())]
        );
        assert!(!cells.concat().concat().contains("ideal"));
        let cells = burndown_cells(80, 24, &early);
        assert!(!cells.concat().concat().contains("today"));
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

    fn flow_stats(count: usize, minutes: Option<i64>, key: &str) -> FlowStageStats {
        FlowStageStats {
            count,
            median_minutes: minutes,
            average_minutes: minutes,
            longest_minutes: minutes,
            longest_key: minutes.map(|_| key.to_string()),
        }
    }

    fn flow_sample() -> FlowView {
        let summary = FlowSummary {
            completed: 2,
            development: flow_stats(2, Some(60), "S-1"),
            review: flow_stats(1, Some(30), "S-1"),
            merge: flow_stats(1, Some(20), "S-1"),
            total: flow_stats(2, Some(90), "S-2"),
        };
        let item = FlowItem {
            key: "S-1".to_string(),
            development_minutes: Some(60),
            review_minutes: Some(30),
            merge_minutes: Some(20),
            total_minutes: Some(110),
            reworks: 0,
            machine: Some("mini".to_string()),
            machine_alias: Some("M6 主机".to_string()),
            points: Some(3),
        };
        let machine_summary = FlowSummary {
            completed: 2,
            development: flow_stats(2, Some(45), "S-2"),
            review: flow_stats(1, Some(25), "S-2"),
            merge: flow_stats(1, Some(35), "S-2"),
            total: flow_stats(2, Some(75), "S-2"),
        };
        FlowView {
            sprint: burndown_sprint(),
            scroll: Default::default(),
            report: FlowReport {
                items: vec![item],
                summary,
                machines: vec![FlowMachine {
                    machine: Some("mini".to_string()),
                    machine_alias: Some("M6 主机".to_string()),
                    summary: machine_summary,
                }],
                merge_capacity: MergeCapacity {
                    merges: 2,
                    gaps: 1,
                    average_gap_minutes: Some(30.0),
                    merges_per_hour: Some(2.0),
                    average_in_progress: Some(1.5),
                },
            },
        }
    }

    #[test]
    fn renders_flow_summary_by_machine_and_capacity() {
        let flow = flow_sample();
        let big = screen_cells(120, 40, |frame| {
            draw_flow(frame, &flow, frame.area());
        });
        let text: String = big
            .iter()
            .map(|row| row.concat())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("Flow · sprint-1"), "{text}");
        assert!(text.contains("Stage"), "{text}");
        assert!(text.contains("Development"), "{text}");
        assert!(text.contains("1h 0m"), "{text}");
        assert!(text.contains("Machine: M6 主机 · Done: 2"), "{text}");
        assert!(text.contains("45m"), "{text}");
        assert!(text.contains("35m (S-2)"), "{text}");
        assert!(text.contains("Average gap (1 gap(s)): 30m"), "{text}");
        assert!(text.contains("Merges per hour: 2.0"), "{text}");
        assert!(text.contains("Average items in progress: 1.5"), "{text}");

        // In a small window the summary and the machine stats are at the top, and the
        // merge capacity is reached by scrolling.
        let small = flow_sample();
        let top = screen_cells(80, 24, |frame| {
            assert!(draw_flow(frame, &small, frame.area()));
        });
        let top: String = top
            .iter()
            .map(|row| row.concat())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(top.contains("Development"), "{top}");
        assert!(top.contains("Machine: M6 主机 · Done: 2"), "{top}");
        assert!(top.contains("45m"), "{top}");
        small.scroll.set(u16::MAX);
        let bottom = screen_cells(80, 24, |frame| {
            draw_flow(frame, &small, frame.area());
        });
        let bottom: String = bottom
            .iter()
            .map(|row| row.concat())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(bottom.contains("Average gap (1 gap(s)): 30m"), "{bottom}");
        assert!(bottom.contains("Merges per hour: 2.0"), "{bottom}");
        assert!(
            bottom.contains("Average items in progress: 1.5"),
            "{bottom}"
        );

        for (width, height) in [(20, 8), (40, 12), (60, 20)] {
            screen_cells(width, height, |frame| {
                draw_flow(frame, &flow, frame.area());
            });
        }
    }

    /// A narrow window has no room for the four columns side by side. Nothing is cut off:
    /// what does not fit continues below, where scrolling reaches it.
    #[test]
    fn the_flow_window_keeps_every_column_in_a_narrow_window() {
        let flow = flow_sample();
        let cells = screen_cells(60, 60, |frame| {
            draw_flow(frame, &flow, frame.area());
        });
        let text: String = cells
            .iter()
            .map(|row| row.concat())
            .collect::<Vec<_>>()
            .join("\n");
        let compact: String = text
            .chars()
            .filter(|c| !c.is_whitespace() && !"│╭╮╰╯─".contains(*c))
            .collect();
        for expected in [
            "Longest",
            "1h0m(S-1)",
            "35m(S-2)",
            "Averagegap(1gap(s)):30m",
        ] {
            assert!(compact.contains(expected), "no {expected}: {text}");
        }
    }

    #[test]
    fn renders_an_empty_flow_report() {
        let flow = FlowView {
            sprint: burndown_sprint(),
            scroll: Default::default(),
            report: FlowReport {
                items: Vec::new(),
                summary: FlowSummary::default(),
                machines: Vec::new(),
                merge_capacity: MergeCapacity::default(),
            },
        };
        let cells = screen_cells(80, 24, |frame| {
            draw_flow(frame, &flow, frame.area());
        });
        let text: String = cells
            .iter()
            .map(|row| row.concat())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("No completed items."), "{text}");
        assert!(text.contains("Average gap (0 gap(s)): -"), "{text}");
        assert!(text.contains("Merges per hour: -"), "{text}");
        assert!(text.contains("Average items in progress: -"), "{text}");
    }

    #[test]
    fn renders_swimlane_groups_and_cycles() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.swimlane = Some(SwimlaneView {
            items: view.items.clone(),
            filter: String::new(),
            hidden: 0,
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

    #[test]
    fn the_lane_without_a_machine_comes_last() {
        let item = |machine: Option<&str>, id: i64| Item {
            id,
            key: format!("S-{id}"),
            machine: machine.map(str::to_string),
            ..sample_view().items[0].clone()
        };
        // Even next to a machine with that name.
        let items = [
            item(None, 1),
            item(Some("vps"), 2),
            item(Some("unassigned"), 3),
            item(Some("air"), 4),
            item(None, 5),
            item(Some("vps"), 6),
        ];
        let groups = swimlane_groups(&items, SwimlaneGroup::Machine, &BoardView::default());
        let groups: Vec<(&str, usize)> = groups
            .iter()
            .map(|(name, buckets)| (name.as_str(), buckets.iter().map(Vec::len).sum()))
            .collect();
        assert_eq!(
            groups,
            [("air", 1), ("unassigned", 1), ("vps", 2), ("unassigned", 2)]
        );
    }

    #[test]
    fn a_swimlane_names_the_alias_of_a_machine() {
        let item = |id: i64| Item {
            id,
            key: format!("S-{id}"),
            machine: Some("next-m6".to_string()),
            ..sample_view().items[0].clone()
        };
        let items = vec![item(1), item(2)];
        let mut view = BoardView::default();
        view.machine_aliases
            .insert("next-m6".to_string(), "M6 主机".to_string());
        let groups = swimlane_groups(&items, SwimlaneGroup::Machine, &view);
        assert_eq!(groups[0].0, "M6 主机");
        let lane = SwimlaneView {
            items,
            filter: String::new(),
            hidden: 0,
            group_by: SwimlaneGroup::Machine,
        };
        let cells = screen_cells(120, 40, |frame| {
            draw_swimlane(frame, &view, &lane, frame.area())
        });
        let text: String = cells.concat().concat();
        assert!(text.contains("M6 主机 (2)"), "{text}");
        assert!(!text.contains("next-m6"), "{text}");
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
            filter: String::new(),
            hidden: 0,
            group_by: SwimlaneGroup::Label,
        };
        let cells = screen_cells(width, 40, |frame| {
            draw_swimlane(frame, &BoardView::default(), &lane, frame.area())
        });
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

    /// They come in the order of the columns of the board.
    #[test]
    fn a_swimlane_cell_keeps_the_order_of_the_items() {
        let mut items = labelled("a", [2, 4, 3, 1]);
        items.extend(labelled("b", [7, 6, 5]));
        for item in &mut items {
            item.status = Status::Done;
        }
        items.extend(labelled("b", [8, 12, 10, 11]));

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

    /// The title of the swimlanes and the first row below it, without the frame.
    fn swimlane_top(width: u16, lane: SwimlaneView) -> [String; 2] {
        let cells = screen_cells(width, 40, |frame| {
            draw_swimlane(frame, &BoardView::default(), &lane, frame.area())
        });
        let is_top = |row: &Vec<String>| row.concat().contains(tr("Swimlanes"));
        let top = cells.iter().position(is_top).expect("the title");
        [&cells[top], &cells[top + 1]].map(|row| {
            let frame = ['│', '╭', '╮', '─', ' '];
            row.concat().trim_matches(frame).to_string()
        })
    }

    #[test]
    fn an_empty_swimlane_says_whether_that_is_due_to_the_filter() {
        for (locale, nothing, filtered) in [
            (
                Locale::En,
                ["Swimlanes · by kind", "No items to show."],
                [
                    "Swimlanes · by kind · filter: 重试 api",
                    "No items here match the filter.",
                ],
            ),
            (
                Locale::Zh,
                ["泳道图 · 按类型", "没有可显示的工作项。"],
                [
                    "泳道图 · 按类型 · 过滤：重试 api",
                    "这里没有匹配过滤条件的工作项。",
                ],
            ),
        ] {
            TEST_LOCALE.set(Some(locale));
            let top = |filter: &str, hidden| {
                let lane = SwimlaneView {
                    items: Vec::new(),
                    filter: filter.to_string(),
                    hidden,
                    group_by: SwimlaneGroup::Kind,
                };
                swimlane_top(80, lane)
            };
            assert_eq!(top("", 0), nothing);
            assert_eq!(top("重试 api", 3), filtered);
            // Without the filter there would be nothing either.
            assert_eq!(top("重试 api", 0), [filtered[0], nothing[1]]);
        }
    }

    #[test]
    fn the_swimlanes_name_the_filter_as_far_as_there_is_room() {
        let title = |width, filter: &str| {
            let lane = SwimlaneView {
                items: labelled("a", 1..3),
                filter: filter.to_string(),
                hidden: 1,
                group_by: SwimlaneGroup::Label,
            };
            swimlane_top(width, lane)[0].clone()
        };
        assert_eq!(title(80, ""), "Swimlanes · by label");
        assert_eq!(title(80, "retry"), "Swimlanes · by label · filter: retry");
        let long = "retry uploads and downloads ".repeat(9);
        for width in [80, 120, 200] {
            let title = title(width, &long);
            assert!(
                title.starts_with("Swimlanes · by label · filter: retry uploads"),
                "{title}"
            );
            assert!(title.ends_with('…'), "{title}");
        }
    }
}
