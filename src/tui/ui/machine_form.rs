//! The form for the alias and the colour of a Machine.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};

use super::forms::{
    Button, draw_buttons, draw_fields, draw_problem, form_row, problem_lines, problem_rows,
};
use super::i18n::{fill, tr};
use super::machines::color_with;
use super::marks::MACHINE;
use super::theme::{chosen_machine_color, gray, muted_text, yellow};
use super::wrap::wrapped;
use super::{active_style, active_text, centered_rect_fixed, clear_popup, discard_question};
use crate::tui::app::{BoardView, FormField, MachineField, MachineForm, Modal, Target};

/// The colour that the board shows the Machine in once this is saved. `None` while a number is
/// being written.
fn color_of(view: &BoardView, form: &MachineForm) -> Option<Color> {
    let chosen = form.chosen_color();
    let is_whole = chosen.is_some() || form.color.is_empty();
    is_whole.then(|| color_with(view, &form.machine, chosen))
}

/// What there is to say about the present field, and in which colour.
fn note(form: &MachineForm) -> (String, Color) {
    if let Some(chosen) = form.chosen_color()
        && chosen_machine_color(chosen).is_none()
    {
        let text = "this terminal cannot show it, so the board gives the machine another colour";
        return (tr(text).to_string(), yellow());
    }
    let text = match form.field {
        MachineField::Color => {
            tr("from the list, or # and six digits, such as #208090").to_string()
        }
        _ if form.alias.trim().is_empty() => {
            fill("without an alias, the board shows {}", &[&form.machine])
        }
        _ => tr("all boards show it like this").to_string(),
    };
    (text, muted_text())
}

pub(super) fn draw_machine_form(
    frame: &mut Frame,
    view: &BoardView,
    form: &MachineForm,
    asks: bool,
    area: Rect,
) -> bool {
    const WIDTH: u16 = 60;
    /// The header and two fields.
    const FIELDS: u16 = 3;
    /// It keeps its size while the human goes through the fields: there is a finger on it.
    const NOTE: usize = 2;

    let popup_width = WIDTH.min(area.width);
    let width = usize::from(popup_width.saturating_sub(2));
    let problem = problem_lines(view, Modal::MachineForm, popup_width.saturating_sub(2));
    let problem_count = u16::try_from(problem.len()).unwrap_or(u16::MAX);
    let (note, note_color) = note(form);
    let note = wrapped([Line::styled(note, Style::default().fg(note_color))], width);
    let note_rows = u16::try_from(note.len().max(NOTE)).unwrap_or(u16::MAX);
    // With the frame, a blank line, how the Machine looks, and the buttons.
    let height = note_rows
        .saturating_add(FIELDS + 5)
        .saturating_add(problem_count)
        .min(area.height);
    let popup = centered_rect_fixed(popup_width, height, area);
    let title = fill("Alias and colour of {}", &[&form.machine]);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {title} "))
        .title_bottom(discard_question(asks));
    let inner = block.inner(popup);
    clear_popup(frame, popup);
    frame.render_widget(block, popup);
    let has_problem = !problem.is_empty();
    let (fields, look, below, problem_area, buttons) = if has_problem {
        let need = problem_rows(&problem, inner.height, 3);
        let remaining = inner.height.saturating_sub(need.saturating_add(1));
        let fields_height = FIELDS.min(remaining).max(2.min(remaining));
        let remaining = remaining.saturating_sub(fields_height);
        let look_height = u16::from(remaining >= 1);
        let [fields, look, below, problem_area, buttons] = Layout::vertical([
            Constraint::Length(fields_height),
            Constraint::Length(look_height),
            Constraint::Min(0),
            Constraint::Length(need),
            Constraint::Length(1),
        ])
        .areas(inner);
        (fields, look, below, Some(problem_area), buttons)
    } else if inner.height >= 6 {
        let [fields, _, look, below, buttons] = Layout::vertical([
            Constraint::Length(FIELDS),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .areas(inner);
        (fields, look, below, None, buttons)
    } else {
        // Little room: the note and its blank lines go, but the fields and the buttons stay.
        let [fields, _, look, below, buttons] = Layout::vertical([
            Constraint::Length(FIELDS.min(inner.height.saturating_sub(1))),
            Constraint::Length(0),
            Constraint::Length(u16::from(inner.height == 5)),
            Constraint::Length(0),
            Constraint::Length(1),
        ])
        .areas(inner);
        (fields, look, below, None, buttons)
    };

    let is_alias = form.field == MachineField::Alias;
    let is_color = form.field == MachineField::Color;
    let color = color_of(view, form);
    let in_color = Style::default().fg(color.unwrap_or_else(muted_text));
    let color_name = match &form.color[..] {
        "" => tr("automatic").to_string(),
        number if form.is_number() => active_text(is_color, number),
        name => name.to_string(),
    };
    let color_style = if is_color {
        // On the background of the active field, only its own colour is readable.
        Style::default()
    } else {
        in_color
    };
    let color_value = Line::from(vec![
        Span::styled(format!("{}{color_name}", MACHINE.symbol), color_style),
        Span::raw(" ▾"),
    ]);
    let rows = vec![
        form_row("Alias", active_text(is_alias, &form.alias), is_alias),
        form_row("Colour", color_value, is_color),
    ];
    let targets = [MachineField::Alias, MachineField::Color].map(FormField::Machine);
    let focused = matches!(form.field, MachineField::Alias | MachineField::Color)
        .then_some(FormField::Machine(form.field));
    draw_fields(frame, view, &targets, focused, rows, 10, fields);

    let alias = form.alias.trim();
    let shown = if alias.is_empty() {
        &form.machine
    } else {
        alias
    };
    let mut line = Line::from(Span::styled(format!("{}{shown}", MACHINE.symbol), in_color));
    if !alias.is_empty() {
        let name = format!(" ({})", form.machine);
        line.push_span(Span::styled(name, Style::default().fg(muted_text())));
    }
    if look.height > 0 {
        frame.render_widget(line, look);
    }
    if below.height > 0 {
        frame.render_widget(Paragraph::new(note), below);
    }
    let overflow = problem_area
        .is_some_and(|area| draw_problem(frame, view, Modal::MachineForm, &problem, area));

    let button = |field, label| Button {
        target: Target::Field(FormField::Machine(field)),
        label: tr(label),
        style: if form.field == field {
            active_style()
        } else {
            Style::default().fg(gray())
        },
    };
    let save = button(MachineField::Save, "[ Save ]");
    let cancel = button(MachineField::Cancel, "[ Cancel ]");
    draw_buttons(frame, view, &[save, cancel], buttons);
    overflow
}

#[cfg(test)]
mod tests {
    use super::*;

    use ratatui::buffer::Buffer;
    use ratatui::layout::Position;

    use crate::domain::ColorName;
    use crate::tui::app::Modal;
    use crate::tui::ui::draw;
    use crate::tui::ui::modal_hints::tests::opened;
    use crate::tui::ui::test_support::*;
    use crate::tui::ui::theme::in_every_theme;

    const SCREEN: Rect = Rect::new(0, 0, 100, 30);

    /// What the theme shows for a colour that the human chooses.
    fn look_of(chosen: &str) -> Option<Color> {
        chosen_machine_color(chosen.parse().expect("a colour"))
    }

    /// The colour of the last Machine sign on each row that has one, with the text behind it. The
    /// form below the list is wider, so its own can be to the left of that.
    fn signs(buffer: &Buffer) -> Vec<(Color, String)> {
        let sign = MACHINE.symbol.trim();
        let rows = buffer.area.rows().filter_map(|row| {
            let at = row
                .positions()
                .filter(|at| buffer[*at].symbol() == sign)
                .last()?;
            let text = (at.x + 2..row.right()).map(|x| buffer[Position { x, ..at }].symbol());
            let text: String = text.collect();
            let text = text.split(['│', '✓']).next().unwrap_or_default();
            Some((buffer[at].fg, text.trim().to_string()))
        });
        rows.collect()
    }

    fn shown(view: &BoardView) -> Vec<(Color, String)> {
        signs(&frame_buffer(SCREEN, |frame| draw(frame, view)))
    }

    /// The form for `air`. The board below it has no cards, which have such signs as well.
    fn form_for_air() -> BoardView {
        let mut view = opened(Modal::MachineForm);
        view.items.clear();
        view.machine_form.as_mut().expect("the form").machine = "air".to_string();
        view
    }

    #[test]
    fn the_list_has_every_color_in_its_look_and_the_form_shows_the_machine_in_it() {
        in_every_theme(|theme| {
            let mut view = form_for_air();
            let form = view.machine_form.as_mut().expect("the form");
            form.alias = "Mac M6".to_string();
            let mut list = form.color_list();
            // The cursor changes no colour.
            list.selected = 5;
            view.dropdown = Some(list);
            let rows = shown(&view);
            let automatic = color_with(&view, "air", None);
            assert_eq!(rows[0], (automatic, "automatic".to_string()), "{theme}");
            for (row, name) in rows[1..].iter().zip(ColorName::ALL) {
                let color = look_of(name.as_str());
                let expected = (color.expect("a colour"), name.as_str().to_string());
                assert_eq!(*row, expected, "{theme}");
            }
            assert_eq!(rows.len(), ColorName::ALL.len() + 2, "{theme}");
            assert_eq!(rows[rows.len() - 1].1, "#rrggbb", "{theme}");

            view.dropdown = None;
            for name in ColorName::ALL {
                let form = view.machine_form.as_mut().expect("the form");
                form.color = name.as_str().to_string();
                let color = look_of(name.as_str()).expect("a colour");
                let expected = [
                    (color, format!("{} ▾", name.as_str())),
                    (color, "Mac M6 (air)".to_string()),
                ];
                assert_eq!(shown(&view), expected, "{theme}");
            }
        });
    }

    #[test]
    fn a_number_shows_its_look_as_soon_as_it_is_whole() {
        in_every_theme(|theme| {
            let mut view = form_for_air();
            let form = view.machine_form.as_mut().expect("the form");
            form.field = MachineField::Color;
            form.color = "#a98bf".to_string();
            let rows = shown(&view);
            assert_eq!(rows[0].1, "#a98bf_ ▾", "{theme}");
            assert_eq!(rows[1], (muted_text(), "air".to_string()), "{theme}");

            view.machine_form.as_mut().expect("the form").color = "#a98bfb".to_string();
            let look = shown(&view)[1].0;
            let chosen = look_of("#a98bfb");
            let text = frame_buffer(SCREEN, |frame| draw(frame, &view));
            let text: String = text.content().iter().map(|cell| cell.symbol()).collect();
            let automatic = color_with(&view, "air", None);
            assert_eq!(look, chosen.unwrap_or(automatic), "{theme}");
            let says_so = text.contains("this terminal cannot show it");
            assert_eq!(says_so, chosen.is_none(), "{theme}");
        });
    }

    #[test]
    fn a_problem_saving_is_seen_in_a_short_window() {
        let problem = "M4 is already the alias of mini";
        for (width, height) in [(40, 8), (60, 8), (60, 9), (60, 10), (60, 15)] {
            let mut view = form_for_air();
            view.set_form_problem(
                Modal::MachineForm,
                crate::tui::ui::StatusText::verbatim(problem),
                None,
            );
            let cells = screen_cells(width, height, |frame| draw(frame, &view));
            let rows: Vec<String> = cells.iter().map(|row| row.concat()).collect();
            let shown = rows.join("\n");
            assert!(shown.contains(problem), "{width}x{height}: {shown}");
        }
    }
}
