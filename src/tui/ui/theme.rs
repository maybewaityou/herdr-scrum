//! The colour palette, chosen once before the first draw.

use ratatui::style::Color;

use crate::domain::Status;

// Colour palette. The default is Tokyo Night (Night variant); `mono` keeps
// the layout but uses only terminal-default colours.
#[derive(Debug, Clone, Copy)]
struct Theme {
    accent: Color,
    on_accent: Color,
    selection_bg: Color,
    hint_key: Color,
    hint_text: Color,
    /// Text that matters less than the rest but still has to be readable.
    muted_text: Color,
    /// Borders that step back behind the one in `accent`.
    muted_border: Color,
}

impl Theme {
    fn tokyo() -> Self {
        Self {
            accent: Color::Rgb(0x7a, 0xa2, 0xf7),
            on_accent: Color::Rgb(0x1a, 0x1b, 0x26),
            selection_bg: Color::Rgb(0x28, 0x34, 0x57),
            hint_key: Color::Rgb(0x7d, 0xcf, 0xff),
            hint_text: Color::Rgb(0xc0, 0xca, 0xf5),
            muted_text: Color::Rgb(0x9a, 0xa5, 0xce),
            muted_border: Color::Rgb(0x73, 0x7a, 0xa2),
        }
    }

    fn mono() -> Self {
        Self {
            accent: Color::White,
            on_accent: Color::Black,
            selection_bg: Color::DarkGray,
            hint_key: Color::White,
            hint_text: Color::Gray,
            muted_text: Color::Gray,
            muted_border: Color::DarkGray,
        }
    }
}

static THEME: std::sync::OnceLock<Theme> = std::sync::OnceLock::new();

/// Select the TUI palette once, before the first draw. Unknown names fall
/// back to the default Tokyo Night palette.
pub fn set_theme(name: &str) {
    let theme = match name.trim().to_ascii_lowercase().as_str() {
        "mono" | "monochrome" => Theme::mono(),
        _ => Theme::tokyo(),
    };
    let _ = THEME.set(theme);
}

fn theme() -> Theme {
    *THEME.get_or_init(Theme::tokyo)
}

pub(super) fn accent() -> Color {
    theme().accent
}

pub(super) fn on_accent() -> Color {
    theme().on_accent
}

pub(super) fn selection_bg() -> Color {
    theme().selection_bg
}

pub(super) fn hint_key() -> Color {
    theme().hint_key
}

pub(super) fn hint_text() -> Color {
    theme().hint_text
}

pub(super) fn muted_text() -> Color {
    theme().muted_text
}

pub(super) fn muted_border() -> Color {
    theme().muted_border
}

pub(super) fn status_color(status: Status) -> Color {
    match status {
        Status::Backlog => Color::Gray,
        Status::Ready => Color::Cyan,
        Status::InProgress => Color::Green,
        Status::Blocked => Color::Red,
        Status::Review => Color::Yellow,
        Status::Done => Color::Blue,
        Status::Cancelled => muted_text(),
    }
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::style::Color;

    use super::{Theme, accent, hint_text, muted_border, muted_text};
    use crate::tui::app::{BoardView, ItemDetailView, NewItemForm, SprintForm};
    use crate::tui::ui::draw;
    use crate::tui::ui::test_support::*;

    /// The background of Tokyo Night, for which the default theme is made.
    const NIGHT: Color = Color::Rgb(0x1a, 0x1b, 0x26);

    /// The relative luminance of WCAG 2.
    fn luminance(color: Color) -> f64 {
        let Color::Rgb(red, green, blue) = color else {
            panic!("the terminal decides what {color} looks like");
        };
        let linear = |channel: u8| {
            let channel = f64::from(channel) / 255.0;
            if channel <= 0.04045 {
                channel / 12.92
            } else {
                ((channel + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(red) + 0.7152 * linear(green) + 0.0722 * linear(blue)
    }

    /// The contrast ratio of WCAG 2, from 1 to 21.
    fn contrast(one: Color, other: Color) -> f64 {
        let (one, other) = (luminance(one), luminance(other));
        (one.max(other) + 0.05) / (one.min(other) + 0.05)
    }

    /// The colour in which `view` shows the first `text` on the screen.
    fn color_of(view: &BoardView, text: &str) -> Color {
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).expect("terminal");
        terminal.draw(|frame| draw(frame, view)).expect("draw");
        let buffer = terminal.backend().buffer();
        let x = text_x(&terminal, text);
        let y = (0..40)
            .find(|y| text_in_rows(&terminal, text, *y, y + 1))
            .expect("row");
        buffer[(x, y)].fg
    }

    #[test]
    fn the_default_theme_is_readable_on_its_background() {
        let black_on_white = contrast(Color::Rgb(0, 0, 0), Color::Rgb(255, 255, 255));
        assert!((black_on_white - 21.0).abs() < 0.001, "{black_on_white}");

        let theme = Theme::tokyo();
        for (name, color) in [
            ("accent", theme.accent),
            ("hint_key", theme.hint_key),
            ("hint_text", theme.hint_text),
            ("muted_text", theme.muted_text),
        ] {
            let contrast = contrast(color, NIGHT);
            assert!(contrast >= 4.5, "{name}: {contrast:.2}");
        }
        let border = contrast(theme.muted_border, NIGHT);
        assert!(border >= 3.0, "{border:.2}");
        assert!(border < contrast(theme.accent, NIGHT), "{border:.2}");
    }

    #[test]
    fn mono_leaves_every_colour_to_the_terminal() {
        // Without `..`, so that a new colour has to be added here.
        let Theme {
            accent,
            on_accent,
            selection_bg,
            hint_key,
            hint_text,
            muted_text,
            muted_border,
        } = Theme::mono();
        for color in [
            accent,
            on_accent,
            selection_bg,
            hint_key,
            hint_text,
            muted_text,
            muted_border,
        ] {
            assert!(
                !matches!(color, Color::Rgb(..) | Color::Indexed(_)),
                "{color}"
            );
        }
    }

    #[test]
    fn the_board_and_its_overlays_use_the_muted_colours() {
        let mut board = sample_view();
        assert_eq!(color_of(&board, "empty"), muted_text());
        // The first column is selected, the second one is not.
        assert_eq!(color_of(&board, "┌ Backlog"), accent());
        assert_eq!(color_of(&board, "┌ Ready"), muted_border());
        board.show_details = true;
        assert_eq!(color_of(&board, "No item selected"), muted_text());
        board.selected_col = 1;
        assert_eq!(color_of(&board, "events:      (none)"), muted_text());

        let footer = color_of(&board, "Navigate");
        assert_eq!(footer, hint_text());
        let new_item = BoardView {
            new_item: Some(NewItemForm::default()),
            ..sample_view()
        };
        let sprint = BoardView {
            sprint_form: Some(SprintForm::new(14)),
            ..sample_view()
        };
        for form in [new_item, sprint] {
            assert_eq!(color_of(&form, "FIELD"), muted_text());
            assert_eq!(color_of(&form, "VALUE"), muted_text());
            assert_eq!(color_of(&form, "Esc cancel"), footer);
        }
        let help = BoardView {
            help_open: true,
            ..sample_view()
        };
        assert_eq!(color_of(&help, "? / Esc close"), footer);
        let detail = BoardView {
            item_detail: Some(ItemDetailView {
                item: board.items[0].clone(),
                events: Vec::new(),
                scroll: 0,
            }),
            ..sample_view()
        };
        assert_eq!(color_of(&detail, "(none)"), muted_text());
        assert_eq!(color_of(&detail, "r refresh"), footer);
    }

    /// Terminal themes make this colour so dark that text in it disappears.
    #[test]
    fn only_the_theme_uses_dark_gray() {
        let directory = concat!(env!("CARGO_MANIFEST_DIR"), "/src/tui/ui");
        for entry in std::fs::read_dir(directory).expect("directory") {
            let path = entry.expect("entry").path();
            if path.ends_with("theme.rs") {
                continue;
            }
            let source = std::fs::read_to_string(&path).expect("source");
            assert!(!source.contains("DarkGray"), "{}", path.display());
        }
    }
}
