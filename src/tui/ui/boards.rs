//! The list of all boards, and what the header says about those that are not open.

use jiff::{Timestamp, ZonedDateTime};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, ListItem, Paragraph};

use super::board::{operations, progress_label, sprint_days};
use super::i18n::{fill, status_label, tr};
use super::joined::clock;
use super::theme::{gray, yellow};
use super::wrap::wrapped;
use super::{centered_rect_fixed, clear_popup, draw_popup_list, fit_line};
use crate::domain::Status;
use crate::tui::app::{BoardView, ListedBoard, Modal};

const DOT: &str = " · ";
/// Before the numbers of a board, which are below its name.
const INDENT: &str = "    ";

pub(super) fn draw_boards(frame: &mut Frame, view: &BoardView, area: Rect) {
    let boards = &view.boards;
    let height = u16::try_from(2 * boards.len() + 2).unwrap_or(u16::MAX);
    let height = height.min(area.height.saturating_sub(2)).max(4);
    let width = area.width.saturating_sub(4).min(90);
    let popup = centered_rect_fixed(width, height, area);
    clear_popup(frame, popup);

    let selected = view.selected_board().map(ListedBoard::id);
    let selected = boards.iter().position(|board| Some(board.id()) == selected);
    let position = selected.map_or(0, |index| index + 1);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {} · {position}/{} ", tr("Boards"), boards.len()));
    let width = usize::from(block.inner(popup).width);
    let items = boards.iter().enumerate().map(|(index, board)| {
        let heading = heading(board, Some(index) == selected, width);
        ListItem::new(vec![heading, numbers(board, width)])
    });
    let items = items.collect();
    draw_popup_list(frame, view, Modal::Boards, block, items, selected, popup);
}

/// In place of the board that was open here until somebody deleted it.
pub(super) fn draw_deleted(frame: &mut Frame, view: &BoardView, area: Rect) {
    let name = std::slice::from_ref(&view.board_name);
    let (title, what) = if view.was_joined {
        (
            "Board left",
            "{} is not shown on this computer any more. It is still on its main machine.",
        )
    } else {
        ("Board deleted", "{} has been deleted, with all its items.")
    };
    let next = if view.boards.is_empty() {
        "There is no other board."
    } else {
        "You can go on with another board."
    };
    let mut lines = vec![
        Line::from(fill(what, name)),
        Line::from(tr(
            "This window does not show or change anything for it any more.",
        )),
        Line::from(tr(next)),
    ];
    // Why that did not work. The header, where it stands otherwise, is not there.
    if !view.status.is_empty() {
        lines.push(Line::from(""));
        lines.push(Line::styled(view.status.to_string(), warning()));
    }

    let width = area.width.saturating_sub(4).min(76);
    let lines = wrapped(lines, usize::from(width.saturating_sub(2)));
    let height = u16::try_from(lines.len() + 2).unwrap_or(u16::MAX);
    let popup = centered_rect_fixed(width, height.min(area.height), area);
    clear_popup(frame, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {} ", tr(title)));
    frame.render_widget(Paragraph::new(lines).block(block), popup);
}

/// The name of a board, and how many items wait for the human there. A long name is cut.
fn heading(board: &ListedBoard, is_selected: bool, width: usize) -> Line<'static> {
    let style = Style::default().add_modifier(Modifier::BOLD);
    let turns = match board.turns() {
        0 => String::new(),
        turns => format!("  ⚠ {}", fill("your turn: {}", &[turns.to_string()])),
    };
    let turns = Span::styled(turns, warning());
    let marker = if is_selected { "▸ " } else { "  " };
    let open = if board.is_open { "  •" } else { "" };
    let room = width.saturating_sub(turns.width() + Span::raw(open).width());
    let name = Line::styled(format!("{marker}{}", board.label), style);
    let mut line = fit_line(name, room);
    // Cutting a line leaves the style of the line behind.
    line.spans.iter_mut().for_each(|span| span.style = style);
    line.push_span(Span::styled(open, style));
    line.push_span(turns);
    line
}

/// The active sprint and how much is in progress and blocked, as the board itself shows
/// it, then what goes on there. The name of the sprint is cut, but never a number.
fn numbers(board: &ListedBoard, width: usize) -> Line<'static> {
    let gray = Style::default().fg(gray());
    let overview = &board.overview;
    let count = |status, count: u32| format!("{} {count}", status_label(status));
    let mut facts = Vec::new();
    if let Some((sprint, progress)) = &overview.sprint {
        facts.push(Span::styled(progress_label(*progress), gray));
        let days = sprint_days(sprint, ZonedDateTime::now().date());
        let style = if days.is_ending { warning() } else { gray };
        facts.extend(days.label.map(|label| Span::styled(label, style)));
    }
    for (status, number) in [
        (Status::InProgress, overview.in_progress),
        (Status::Blocked, overview.blocked),
    ] {
        facts.push(Span::styled(count(status, number), gray));
    }
    // Short, because it is behind everything else: only a shared board has a copy.
    facts.extend(overview.shared.as_ref().map(|shared| match shared.problem {
        None => Span::styled(tr("shared"), gray),
        Some(_) => Span::styled(tr("copy failed"), warning()),
    }));
    // Only the one that is open is kept up to date, so it matters how old the others are.
    facts.extend(overview.joined.as_ref().map(|joined| {
        let machine = joined.main_machine_shown();
        let text = match joined.made_at {
            Some(at) => fill("on {}, as of {}", &[machine, &clock(at, Timestamp::now())]),
            None => fill("on {}, no copy yet", &[machine]),
        };
        let style = if joined.trouble.is_some() {
            warning()
        } else {
            gray
        };
        Span::styled(text, style)
    }));
    let taken: usize = facts.iter().map(|fact| DOT.len() - 1 + fact.width()).sum();
    let room = width.saturating_sub(INDENT.len() + taken);
    let sprint = match &overview.sprint {
        Some((sprint, _)) => sprint.name.clone(),
        None => tr("no active sprint").to_string(),
    };
    let sprint = fit_line(Line::from(sprint), room).to_string();

    let mut line = Line::from(vec![Span::raw(INDENT), Span::styled(sprint, gray)]);
    let work = work(board).map(|work| Span::styled(work, Style::default().fg(yellow())));
    for fact in facts.into_iter().chain(work) {
        line.push_span(Span::styled(DOT, gray));
        line.push_span(fact);
    }
    fit_line(line, width)
}

/// What the workers do for a board, or that they are done and it has yet to be read.
fn work(board: &ListedBoard) -> Option<String> {
    if !board.pending.is_empty() {
        return Some(operations(&board.pending));
    }
    board.has_report.then(|| tr("a result waits").to_string())
}

/// The same for the boards that the human has left, such as `api: starting S-1`. What it
/// came to is only shown on the board itself.
pub(super) fn work_elsewhere(view: &BoardView) -> String {
    let others = view.boards.iter().filter(|board| !board.is_open);
    let work = others.filter_map(|board| Some(fill("{}: {}", &[&board.label, &work(board)?])));
    work.collect::<Vec<_>>().join(DOT)
}

fn warning() -> Style {
    Style::default().fg(yellow()).add_modifier(Modifier::BOLD)
}

#[cfg(test)]
mod tests {
    use jiff::{Timestamp, ToSpan};

    use super::super::draw;
    use super::super::i18n::{Locale, TEST_LOCALE};
    use super::super::status_text;
    use super::super::test_support::*;
    use super::*;
    use crate::domain::{FailureKind, SharedBoard, SprintProgress};
    use crate::tui::app::{BoardList, SpawnKind};

    /// The rows of the list in a window of this size, without its frame.
    fn rows(view: &BoardView, width: u16, height: u16) -> Vec<String> {
        let cells = screen_cells(width, height, |frame| draw(frame, view));
        let corner = |symbol: &str| {
            let mut rows = cells.iter().enumerate();
            let at = rows.find_map(|(y, row)| Some((y, row.iter().position(|it| it == symbol)?)));
            at.expect("a frame")
        };
        let (top, left) = corner("╭");
        let (bottom, right) = corner("╯");
        let inside = cells[top + 1..bottom].iter();
        let inside = inside.map(|row| row[left + 1..right].concat());
        inside.map(|row| row.trim_end().to_string()).collect()
    }

    fn ends_in(board: &mut ListedBoard, days: i64) {
        let (sprint, _) = board.overview.sprint.as_mut().expect("a sprint");
        let today = ZonedDateTime::now().date();
        sprint.starts_on = (today - 20.days()).to_string();
        sprint.ends_on = (today + (days - 1).days()).to_string();
    }

    fn view(boards: Vec<ListedBoard>, selected: i64) -> BoardView {
        BoardView {
            boards,
            board_list: Some(BoardList { selected }),
            ..BoardView::default()
        }
    }

    /// Long names of boards and sprints, in the width of a narrow terminal.
    #[test]
    fn every_number_is_whole_in_80_columns() {
        let mut waits = listed_board(2, &"billing-service-".repeat(8));
        waits.overview.your_turns = (1..=12).map(|id| format!("S-{id}")).collect();
        let sprint = waits.overview.sprint.as_mut().expect("a sprint");
        sprint.0.name = "invoices-and-refunds-".repeat(4);
        sprint.1 = SprintProgress::Points {
            done: 108,
            total: 240,
        };
        (waits.overview.in_progress, waits.overview.blocked) = (14, 10);
        ends_in(&mut waits, 14);
        let mut open = listed_board(1, "记账小程序");
        let sprint = open.overview.sprint.as_mut().expect("a sprint");
        sprint.0.name = "把账单导入做到可以放心交给别人用的程度".repeat(2);
        ends_in(&mut open, -2);
        let mut quiet = listed_board(3, "notes");
        quiet.overview.sprint = None;
        let view = view(vec![waits, open, quiet], 2);

        for (locale, expected) in [
            (
                Locale::En,
                [
                    "▸ billing-service-billing-service-billing-service-billin…  ⚠ your turn: 12",
                    "    invoices-and-ref… · 108/240pt · 14d left · In Progress 14 · Blocked 10",
                    "  记账小程序  •",
                    "    把账单导入做到可以放… · 3/8pt · overdue 3d · In Progress 2 · Blocked 1",
                    "  notes",
                    "    no active sprint · In Progress 2 · Blocked 1",
                ],
            ),
            (
                Locale::Zh,
                [
                    "▸ billing-service-billing-service-billing-service-billing-s…  ⚠ 轮到你：12",
                    "    invoices-and-refunds-inv… · 108/240点 · 剩 14 天 · 进行中 14 · 阻塞 10",
                    "  记账小程序  •",
                    "    把账单导入做到可以放心交给… · 3/8点 · 已超期 3 天 · 进行中 2 · 阻塞 1",
                    "  notes",
                    "    无活跃冲刺 · 进行中 2 · 阻塞 1",
                ],
            ),
        ] {
            TEST_LOCALE.set(Some(locale));
            assert_eq!(rows(&view, 80, 24), expected);
        }
    }

    #[test]
    fn the_list_says_which_boards_other_machines_can_see() {
        let mut boards: Vec<_> = (1..=3).map(|id| listed_board(id, "api")).collect();
        let fine = SharedBoard::default();
        let problem = fine.failed(Timestamp::now(), "slow".to_string(), FailureKind::Temporary);
        let failing = SharedBoard {
            problem: Some(problem),
            ..fine.clone()
        };
        boards[0].overview.shared = Some(fine);
        boards[1].overview.shared = Some(failing);
        let view = view(boards, 3);
        for (locale, expected) in [
            (
                Locale::En,
                ["Blocked 1 · shared", "Blocked 1 · copy failed", "Blocked 1"],
            ),
            (
                Locale::Zh,
                ["阻塞 1 · 已共享", "阻塞 1 · 副本没有送到", "阻塞 1"],
            ),
        ] {
            TEST_LOCALE.set(Some(locale));
            let rows = rows(&view, 80, 24);
            for (row, end) in [&rows[1], &rows[3], &rows[5]].into_iter().zip(expected) {
                assert!(row.ends_with(end), "{rows:?}");
            }
        }
    }

    #[test]
    fn the_list_says_where_a_joined_board_is_and_how_old_its_copy_is() {
        let now = Timestamp::now();
        let mut boards: Vec<_> = (1..=3).map(|id| listed_board(id, "api")).collect();
        let troubles = [None, Some("the copy is damaged".to_string()), None];
        for (board, trouble) in boards.iter_mut().zip(troubles) {
            board.overview.joined = Some(joined_overview("mac", Some(now), trouble));
        }
        boards[2].overview.joined.as_mut().unwrap().made_at = None;
        let view = view(boards, 3);
        let time = clock(now, now);
        for (locale, copy, none) in [
            (
                Locale::En,
                format!("Blocked 1 · on mac, as of {time}"),
                "Blocked 1 · on mac, no copy yet",
            ),
            (
                Locale::Zh,
                format!("阻塞 1 · 在主机 mac 上，内容截至 {time}"),
                "阻塞 1 · 在主机 mac 上，还没有副本",
            ),
        ] {
            TEST_LOCALE.set(Some(locale));
            let rows = rows(&view, 100, 24);
            for (row, end) in [(1, copy.as_str()), (3, &copy), (5, none)] {
                assert!(rows[row].ends_with(end), "{rows:?}");
            }
        }
    }

    /// Each copy has the alias of its own Main Machine, whatever it is on the board that is open.
    #[test]
    fn the_list_has_the_alias_from_the_copy() {
        TEST_LOCALE.set(Some(Locale::En));
        let mut board = listed_board(1, "api");
        let mut joined = joined_overview("mac", None, None);
        joined.main_alias = Some("Big Mac".to_string());
        board.overview.joined = Some(joined);
        let mut view = view(vec![board], 1);
        view.machine_aliases
            .insert("mac".to_string(), "Mine".to_string());
        let rows = rows(&view, 100, 24);
        assert!(rows[1].ends_with("on Big Mac, no copy yet"), "{rows:?}");
    }

    #[test]
    fn the_list_scrolls_to_the_selected_board() {
        let boards = (1..=20).map(|id| listed_board(id, &format!("board-{id}")));
        let boards: Vec<_> = boards.collect();
        for (selected, title) in [(1, "Boards · 1/20"), (20, "Boards · 20/20")] {
            let view = view(boards.clone(), selected);
            let rows = rows(&view, 80, 24);
            let marked = rows.iter().position(|row| row.starts_with("▸ "));
            let marked = marked.expect("it is on the screen");
            assert_eq!(
                rows[marked].trim_end_matches("  •"),
                format!("▸ board-{selected}")
            );
            assert!(rows[marked + 1].contains("第1期 · 3/8pt"), "{rows:?}");
            let cells = screen_cells(80, 24, |frame| draw(frame, &view));
            assert!(cells.iter().any(|row| row.concat().contains(title)));
        }
    }

    #[test]
    fn what_the_workers_do_on_a_board_stands_with_it() {
        let mut boards = vec![listed_board(1, "api"), listed_board(2, "web")];
        // The status line has what goes on here already.
        boards[0]
            .pending
            .insert("S-9".to_string(), SpawnKind::Review.into());
        boards.push(listed_board(3, "notes"));
        boards[1]
            .pending
            .insert("S-1".to_string(), SpawnKind::Start.into());
        boards[1].has_report = true;
        boards[2].has_report = true;
        let view = view(boards, 1);
        assert_eq!(
            work_elsewhere(&view),
            "web: starting S-1 · notes: a result waits"
        );
        let rows = rows(&view, 120, 24);
        assert!(rows[1].ends_with("Blocked 1 · reviewing S-9"), "{rows:?}");
        assert!(rows[3].ends_with("Blocked 1 · starting S-1"), "{rows:?}");
        assert!(rows[5].ends_with("Blocked 1 · a result waits"), "{rows:?}");
    }

    #[test]
    fn a_window_that_is_too_small_does_not_fail() {
        let view = view((1..=3).map(|id| listed_board(id, "api")).collect(), 3);
        for (width, height) in [(1, 1), (6, 3), (20, 5), (30, 12)] {
            screen_cells(width, height, |frame| draw(frame, &view));
        }
    }

    #[test]
    fn a_deleted_board_is_not_shown_as_an_empty_one() {
        let mut view = sample_view();
        view.board_name = "demo".to_string();
        view.is_deleted = true;
        let screen = |view: &BoardView| rows(view, 120, 20).join("\n");
        let shown = screen(&view);
        for text in ["demo has been deleted", "There is no other board."] {
            assert!(shown.contains(text), "{shown}");
        }
        let all = screen_cells(120, 20, |frame| draw(frame, &view));
        let all: Vec<String> = all.iter().map(|row| row.concat()).collect();
        let all = all.join("\n");
        for column in ["Backlog", "Ready", "In Progress"] {
            assert!(!all.contains(column), "{all}");
        }

        view.boards = vec![listed_board(2, "web")];
        view.error(status_text!("switch to {}: {}", "web", "the disk is gone"));
        let shown = screen(&view);
        for text in [
            "You can go on with another board.",
            "switch to web: the disk is gone",
        ] {
            assert!(shown.contains(text), "{shown}");
        }
    }
}
