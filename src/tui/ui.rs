use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};

use crate::tui::app::App;

pub const COLUMNS: [&str; 6] = [
    "Backlog",
    "Ready",
    "In Progress",
    "Blocked",
    "Review",
    "Done",
];

pub fn draw(frame: &mut Frame, app: &App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(6),
            Constraint::Length(7),
            Constraint::Length(1),
        ])
        .split(frame.area());

    draw_header(frame, app, chunks[0]);
    draw_columns(frame, app, chunks[1]);
    draw_details(frame, app, chunks[2]);
    draw_footer(frame, chunks[3]);
}

fn draw_header(frame: &mut Frame, app: &App, area: Rect) {
    let title = Line::from(vec![
        Span::styled(
            " Scrum ",
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(format!(
            "  M0 scaffold  ·  {}  ·  {}",
            app.herdr_version, app.status
        )),
    ]);

    let header = Paragraph::new(title).block(Block::default().borders(Borders::ALL));
    frame.render_widget(header, area);
}

fn draw_columns(frame: &mut Frame, app: &App, area: Rect) {
    let columns = Layout::default()
        .direction(Direction::Horizontal)
        .constraints(vec![Constraint::Ratio(1, 6); 6])
        .split(area);

    for (index, column_area) in columns.iter().enumerate() {
        let selected = index == app.selected_col;
        let border_style = if selected {
            Style::default().fg(Color::Cyan)
        } else {
            Style::default().fg(Color::DarkGray)
        };

        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(border_style)
            .title(Span::styled(
                format!(" {} ", COLUMNS[index]),
                if selected {
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(Color::Gray)
                },
            ));

        frame.render_widget(Paragraph::new("").block(block), *column_area);
    }
}

fn draw_details(frame: &mut Frame, app: &App, area: Rect) {
    let details = vec![
        Line::from(Span::styled(
            "M0 scaffold: board rendering + typed Herdr client",
            Style::default().add_modifier(Modifier::BOLD),
        )),
        Line::from("SQLite store, work items and the sprint workflow arrive in M1."),
        Line::from(format!("Herdr: {}", app.status)),
        Line::from("Columns: Backlog / Ready / In Progress / Blocked / Review / Done"),
    ];

    let paragraph = Paragraph::new(details)
        .block(Block::default().borders(Borders::ALL).title(" Details "))
        .wrap(Wrap { trim: true });

    frame.render_widget(paragraph, area);
}

fn draw_footer(frame: &mut Frame, area: Rect) {
    let footer = Line::from("q quit  ·  h/l column  ·  j/k item  ·  r reload  ·  Herdr: prefix+s");
    frame.render_widget(
        Paragraph::new(footer).style(Style::default().fg(Color::DarkGray)),
        area,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::app::App;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    #[test]
    fn renders_empty_board_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let app = App::new();

        terminal
            .draw(|frame| draw(frame, &app))
            .expect("draw should succeed");
    }
}
