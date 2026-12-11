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
}

impl Theme {
    fn tokyo() -> Self {
        Self {
            accent: Color::Rgb(0x7a, 0xa2, 0xf7),
            on_accent: Color::Rgb(0x1a, 0x1b, 0x26),
            selection_bg: Color::Rgb(0x28, 0x34, 0x57),
            hint_key: Color::Rgb(0x7d, 0xcf, 0xff),
            hint_text: Color::Rgb(0xc0, 0xca, 0xf5),
        }
    }

    fn mono() -> Self {
        Self {
            accent: Color::White,
            on_accent: Color::Black,
            selection_bg: Color::DarkGray,
            hint_key: Color::White,
            hint_text: Color::Gray,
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

pub(super) fn status_color(status: Status) -> Color {
    match status {
        Status::Backlog => Color::Gray,
        Status::Ready => Color::Cyan,
        Status::InProgress => Color::Green,
        Status::Blocked => Color::Red,
        Status::Review => Color::Yellow,
        Status::Done => Color::Blue,
        Status::Cancelled => Color::DarkGray,
    }
}
