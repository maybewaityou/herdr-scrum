//! The colours of the Machines, and choosing one for items.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, ListItem, Paragraph};

use super::dialogs::selected_text;
use super::i18n::{fill, tr};
use super::theme::{machine_colors, muted_text, red};
use super::wrap::wrapped;
use super::{centered_rect_fixed, clear_popup, discard_question, draw_popup_list};
use crate::tui::app::{BoardView, MachineChoice, MachinePicker, Modal};

/// Stands before the name of a Machine.
pub(super) const MACHINE_MARK: &str = "▣ ";

/// The colour of the Machine `name` on this board.
pub(super) fn machine_color(view: &BoardView, name: &str) -> Color {
    let colors = machine_colors();
    let names = view.machines.iter().map(String::as_str);
    colors[color_of(name, names, colors.len())]
}

/// Which of the `colors` a name has among `names`, which are in alphabetical order.
///
/// It depends on nothing but the names, so that it is the same after every start. Another
/// name leaves most of them as they are, and none is used twice while there are enough.
fn color_of<'a>(name: &str, names: impl Iterator<Item = &'a str>, colors: usize) -> usize {
    let mut is_taken = vec![false; colors];
    for other in names {
        let first = (hash(other) % colors as u64) as usize;
        let mut free = (first..colors).chain(0..first);
        let color = free.find(|color| !is_taken[*color]).unwrap_or(first);
        if other == name {
            return color;
        }
        is_taken[color] = true;
    }
    (hash(name) % colors as u64) as usize
}

/// FNV-1a. That of the standard library may change with its version.
fn hash(name: &str) -> u64 {
    name.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

pub(super) fn draw_machines(
    frame: &mut Frame,
    view: &BoardView,
    picker: &MachinePicker,
    asks: bool,
    area: Rect,
) {
    const WIDTH: u16 = 60;

    let width = usize::from(WIDTH.min(area.width).saturating_sub(2));
    let rule = tr("a name has 1 to 32 lowercase letters, digits or hyphens");
    let color = if picker.is_refused() {
        red()
    } else {
        muted_text()
    };
    let rule = wrapped([Line::styled(rule, Style::default().fg(color))], width);
    // All names count, so that the popup keeps its size while one is typed. One row is for
    // a new name, or for none.
    let height = u16::try_from(picker.known.len() + 1 + rule.len() + 3).unwrap_or(u16::MAX);
    let popup = centered_rect_fixed(WIDTH, height.min(area.height), area);
    clear_popup(frame, popup);

    let title = match &picker.item_keys[..] {
        [key] => fill("Assign {} to a machine", &[key]),
        keys => fill(
            "Assign {} marked item(s) to a machine",
            &[&keys.len().to_string()],
        ),
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {title} "))
        .title_bottom(discard_question(asks));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    let rule_rows = u16::try_from(rule.len()).unwrap_or(u16::MAX);
    let [input, list, below] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(rule_rows),
    ])
    .areas(inner);
    let text = fill("name: {}_", &[&picker.input]);
    frame.render_widget(Paragraph::new(text), input);
    frame.render_widget(Paragraph::new(rule), below);

    let choices = picker.choices();
    let rows = choices.iter().enumerate().map(|(row, choice)| {
        let is_selected = row == picker.selected;
        let style = selected_text(is_selected);
        let cursor = Span::styled(if is_selected { "▸ " } else { "  " }, style);
        let named = |name: &str| {
            let style = style.fg(machine_color(view, name));
            Span::styled(format!("{MACHINE_MARK}{name}"), style)
        };
        let mut line = Line::from(cursor);
        match choice {
            MachineChoice::Known(name) => {
                line.push_span(named(name));
                if picker.current.contains(*name) {
                    let now = format!("  {}", tr("(now)"));
                    line.push_span(Span::styled(now, style.fg(muted_text())));
                }
            }
            MachineChoice::New(name) => {
                line.push_span(Span::styled(format!("{} ", tr("new:")), style));
                line.push_span(named(name));
            }
            MachineChoice::Nobody => {
                line.push_span(Span::styled(tr("cancel the assignment"), style));
            }
        }
        ListItem::new(line)
    });
    let selected = Some(picker.selected);
    draw_popup_list(
        frame,
        view,
        Modal::Machines,
        Block::default(),
        rows.collect(),
        selected,
        list,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn colors_of(names: &[&str]) -> Vec<usize> {
        let color = |name: &&str| color_of(name, names.iter().copied(), 6);
        names.iter().map(color).collect()
    }

    #[test]
    fn no_two_machines_have_the_same_color_while_there_are_enough() {
        let names = ["air", "builder", "m4-pro", "mini", "studio", "vps", "work"];
        for few in 1..=6 {
            for names in names.windows(few) {
                let mut colors = colors_of(names);
                assert_eq!(colors, colors_of(names), "the same names, the same colours");
                colors.sort_unstable();
                colors.dedup();
                assert_eq!(colors.len(), few, "{names:?}");
            }
        }
        // With more of them, each still has one.
        assert!(colors_of(&names).iter().all(|color| *color < 6));
        // So has one that the board does not know yet.
        assert!(color_of("new", ["mini"].into_iter(), 6) < 6);
    }
}
