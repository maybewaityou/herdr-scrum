//! The colour palette, chosen once before the first draw.

use ratatui::style::{Color, Modifier, Style};

use crate::domain::machine_color::ColorName;
use crate::domain::{MachineColor, Status};
use crate::tui::input::Rgb;

/// The colours of a progress bar in a terminal that shows no shades between two of them. The light
/// has two steps there, one in its middle and one on both sides of that. The middle differs from the
/// bar also where only 16 colours are left of 256, as in GNU Screen 4.0.
#[derive(Debug, Clone, Copy)]
struct PlainBar {
    /// What is done, by priority.
    done: [Color; 5],
    done_beside: Color,
    done_middle: Color,
    rest: Color,
    selected_rest: Color,
    rest_beside: Color,
    /// By priority, as that colour shines through.
    rest_middle: [Color; 5],
}

// The default is Tokyo Night, in the variant that suits the background of the
// terminal; `mono` keeps the layout but uses only terminal-default colours.
#[derive(Debug, Clone, Copy)]
struct Theme {
    /// All that has no colour of its own.
    text: Color,
    accent: Color,
    on_accent: Color,
    selection_bg: Color,
    /// Behind a card that has just come from another column.
    landed_bg: Color,
    /// What stands out most from the background: where the light on a progress bar is brightest.
    glow: Color,
    /// Whether the terminal can show any shade between two colours. If not, progress bars have the
    /// colours in `plain_bar`.
    has_shades: bool,
    plain_bar: PlainBar,
    hint_key: Color,
    hint_text: Color,
    /// Text that matters less than the rest but still has to be readable.
    muted_text: Color,
    /// Borders that step back behind the one in `accent`.
    muted_border: Color,
    /// The same on the background of the selected card, where that would hardly be visible.
    selected_border: Color,
    /// Cards in a column that is finished with.
    dimmed: Style,
    red: Color,
    yellow: Color,
    green: Color,
    cyan: Color,
    blue: Color,
    gray: Color,
    /// For the names that the human can choose for a Machine, in the order of `ColorName`. None
    /// looks like red, yellow or green, which stand for the state of an item.
    named: [Color; ColorName::ALL.len()],
    /// Set if the theme only has the colours of the terminal: those that Machines have by
    /// themselves. In the other themes these are the first of `named`.
    unchosen: Option<[Color; 6]>,
    /// Those of the priorities, from P1 to P5: the more urgent, the warmer.
    priorities: [Color; 5],
}

impl Theme {
    /// For dark terminals: the Night variant.
    fn dark() -> Self {
        Self {
            accent: Color::Rgb(0x7a, 0xa2, 0xf7),
            on_accent: Color::Rgb(0x1a, 0x1b, 0x26),
            selection_bg: Color::Rgb(0x28, 0x34, 0x57),
            landed_bg: Color::Rgb(0x1b, 0x35, 0x32),
            glow: Color::Rgb(0xff, 0xff, 0xff),
            has_shades: true,
            plain_bar: PlainBar {
                done: [210, 215, 75, 80, 248].map(Color::Indexed),
                done_beside: Color::Indexed(252),
                done_middle: Color::Indexed(231),
                rest: Color::Indexed(102),
                selected_rest: Color::Indexed(102),
                rest_beside: Color::Indexed(247),
                rest_middle: [210, 215, 75, 80, 248].map(Color::Indexed),
            },
            hint_key: Color::Rgb(0x7d, 0xcf, 0xff),
            hint_text: Color::Rgb(0xc0, 0xca, 0xf5),
            muted_text: Color::Rgb(0x9a, 0xa5, 0xce),
            muted_border: Color::Rgb(0x73, 0x7a, 0xa2),
            selected_border: Color::Rgb(0x7b, 0x82, 0xab),
            named: [
                Color::Rgb(0x2e, 0xe2, 0xfa),
                Color::Rgb(0x4d, 0xac, 0xcb),
                Color::Rgb(0x6c, 0x9c, 0xff),
                Color::Rgb(0xa9, 0x8b, 0xfb),
                Color::Rgb(0xdf, 0xb0, 0xff),
                Color::Rgb(0xfb, 0x68, 0xea),
                Color::Rgb(0x38, 0xd1, 0xc2),
                Color::Rgb(0x90, 0xed, 0xbd),
                Color::Rgb(0xa8, 0xb0, 0xfb),
                Color::Rgb(0xd5, 0x7d, 0xfe),
                Color::Rgb(0xff, 0x66, 0xb7),
                Color::Rgb(0xfb, 0xa9, 0xbd),
                Color::Rgb(0xfc, 0x91, 0x76),
                Color::Rgb(0xf3, 0x89, 0x00),
                Color::Rgb(0xc1, 0x95, 0x78),
                Color::Rgb(0xd3, 0xd8, 0xe4),
            ],
            unchosen: None,
            priorities: [
                Color::Rgb(0xff, 0x75, 0x7f),
                Color::Rgb(0xff, 0xa6, 0x57),
                Color::Rgb(0x6e, 0xa8, 0xff),
                Color::Rgb(0x3f, 0xd6, 0xd0),
                Color::Rgb(0xa3, 0xa7, 0xb3),
            ],
            ..Self::mono()
        }
    }

    /// For light terminals: the hues of the Day variant, but darker, because those
    /// are hard to read as text. Nothing is left to the terminal: what it shows as
    /// yellow, gray or dimmed is often too pale on a light background.
    fn light() -> Self {
        let muted_text = Color::Rgb(0x45, 0x4c, 0x73);
        Self {
            text: Color::Rgb(0x2a, 0x35, 0x60),
            accent: Color::Rgb(0x1d, 0x4a, 0x9e),
            on_accent: Color::Rgb(0xff, 0xff, 0xff),
            selection_bg: Color::Rgb(0xc0, 0xca, 0xec),
            landed_bg: Color::Rgb(0xcf, 0xe6, 0xd3),
            glow: Color::Rgb(0x00, 0x00, 0x00),
            has_shades: true,
            plain_bar: PlainBar {
                done: [124, 94, 25, 23, 240].map(Color::Indexed),
                done_beside: Color::Indexed(236),
                done_middle: Color::Indexed(16),
                rest: Color::Indexed(243),
                selected_rest: Color::Indexed(242),
                rest_beside: Color::Indexed(240),
                // The gray of P5 would be hard to tell from that of the rest.
                rest_middle: [124, 94, 25, 23, 236].map(Color::Indexed),
            },
            hint_key: Color::Rgb(0x00, 0x54, 0x6e),
            hint_text: Color::Rgb(0x34, 0x3b, 0x58),
            muted_text,
            muted_border: Color::Rgb(0x74, 0x7c, 0xa6),
            selected_border: Color::Rgb(0x65, 0x6d, 0x98),
            dimmed: Style::new().fg(muted_text),
            red: Color::Rgb(0x9c, 0x10, 0x38),
            yellow: Color::Rgb(0x6b, 0x4a, 0x00),
            green: Color::Rgb(0x2f, 0x55, 0x16),
            cyan: Color::Rgb(0x00, 0x54, 0x6e),
            blue: Color::Rgb(0x1d, 0x4a, 0x9e),
            gray: Color::Rgb(0x40, 0x47, 0x66),
            named: [
                Color::Rgb(0x1f, 0x56, 0x6b),
                Color::Rgb(0x00, 0x50, 0xb8),
                Color::Rgb(0x1c, 0x1c, 0x8f),
                Color::Rgb(0x6a, 0x10, 0xd8),
                Color::Rgb(0x5b, 0x3a, 0x6e),
                Color::Rgb(0x8a, 0x0a, 0x86),
                Color::Rgb(0x05, 0x47, 0x40),
                Color::Rgb(0x00, 0x61, 0x4e),
                Color::Rgb(0x45, 0x2e, 0xa4),
                Color::Rgb(0x4b, 0x11, 0x82),
                Color::Rgb(0xa5, 0x05, 0x6a),
                Color::Rgb(0x6e, 0x14, 0x42),
                Color::Rgb(0x80, 0x1e, 0x10),
                Color::Rgb(0x8e, 0x3c, 0x03),
                Color::Rgb(0x54, 0x2e, 0x0c),
                Color::Rgb(0x45, 0x45, 0x4a),
            ],
            unchosen: None,
            priorities: [
                Color::Rgb(0xaa, 0x00, 0x28),
                Color::Rgb(0x8a, 0x3d, 0x00),
                Color::Rgb(0x0a, 0x4c, 0xc0),
                Color::Rgb(0x00, 0x4a, 0x55),
                Color::Rgb(0x58, 0x52, 0x50),
            ],
        }
    }

    fn mono() -> Self {
        let priorities = [
            Color::LightRed,
            Color::LightYellow,
            Color::LightBlue,
            Color::Cyan,
            Color::Gray,
        ];
        Self {
            text: Color::Reset,
            accent: Color::White,
            on_accent: Color::Black,
            selection_bg: Color::DarkGray,
            // The bars beside the card have to do: a colour of the terminal could hide its text.
            landed_bg: Color::Reset,
            glow: Color::White,
            has_shades: false,
            plain_bar: PlainBar {
                done: priorities,
                done_beside: Color::Gray,
                done_middle: Color::White,
                rest: Color::DarkGray,
                selected_rest: Color::Black,
                rest_beside: Color::Gray,
                rest_middle: priorities,
            },
            hint_key: Color::White,
            hint_text: Color::Gray,
            muted_text: Color::Gray,
            muted_border: Color::DarkGray,
            selected_border: Color::Black,
            dimmed: Style::new().add_modifier(Modifier::DIM),
            red: Color::Red,
            yellow: Color::Yellow,
            green: Color::Green,
            cyan: Color::Cyan,
            blue: Color::Blue,
            gray: Color::Gray,
            // Without `Blue`, which is hard to read on a dark background, and without those that
            // stand for a state. So several are the same, and the warm ones are `LightMagenta`.
            named: [
                Color::LightCyan,
                Color::Cyan,
                Color::LightBlue,
                Color::Magenta,
                Color::LightMagenta,
                Color::LightMagenta,
                Color::Cyan,
                Color::LightCyan,
                Color::LightBlue,
                Color::Magenta,
                Color::Magenta,
                Color::LightMagenta,
                Color::LightMagenta,
                Color::LightMagenta,
                Color::Gray,
                Color::Gray,
            ],
            unchosen: Some([
                Color::Cyan,
                Color::Blue,
                Color::Magenta,
                Color::LightCyan,
                Color::LightBlue,
                Color::LightMagenta,
            ]),
            priorities,
        }
    }

    /// The theme that the user calls `name`. Only the default, which is also what
    /// unknown names mean, asks for the background of the terminal. Without an
    /// answer it is dark.
    fn choose(name: &str, background: impl FnOnce() -> Option<Rgb>) -> Self {
        match name.trim().to_ascii_lowercase().as_str() {
            "mono" | "monochrome" => Self::mono(),
            "dark" => Self::dark(),
            "light" => Self::light(),
            _ if background().is_some_and(is_light) => Self::light(),
            _ => Self::dark(),
        }
    }

    /// The same with the colours that the terminal can show. `variable` gives what is set in the
    /// environment.
    fn for_terminal(
        name: &str,
        background: impl FnOnce() -> Option<Rgb>,
        variable: impl Fn(&str) -> Option<String>,
    ) -> Self {
        let mut theme = Self::choose(name, background);
        theme.has_shades &= shows_all_colors(variable);
        theme
    }
}

/// Whether the terminal is known to show any RGB colour as it is, and not as the nearest one of a
/// few, or not at all. `COLORTERM` does not come along through `ssh`.
///
/// In GNU Screen, both variables tell of the terminal around it: `COLORTERM` is still set, and
/// `TERM` is `screen.xterm-ghostty`, for example. But Screen 4.0 takes the numbers of an RGB colour
/// for something else, and Screen 5 only knows them if its user has asked for that. In tmux, `TERM`
/// can begin with `screen` as well, but tmux finds the nearest colour itself where it has to.
fn shows_all_colors(variable: impl Fn(&str) -> Option<String>) -> bool {
    let [colorterm, term] = ["COLORTERM", "TERM"].map(|it| variable(it).unwrap_or_default());
    let is_set = |name| variable(name).is_some_and(|value| !value.is_empty());
    if is_set("STY") || (term.starts_with("screen") && !is_set("TMUX")) {
        return false;
    }
    let known = ["direct", "kitty", "ghostty", "alacritty", "wezterm", "foot"];
    matches!(&*colorterm, "truecolor" | "24bit") || known.iter().any(|name| term.contains(name))
}

/// How much light a channel of an sRGB colour stands for, from 0 to 1.
fn linear(channel: u8) -> f64 {
    let channel = f64::from(channel) / 255.0;
    if channel <= 0.04045 {
        channel / 12.92
    } else {
        ((channel + 0.055) / 1.055).powf(2.4)
    }
}

/// The relative luminance of WCAG 2, from 0 to 1.
fn luminance((red, green, blue): Rgb) -> f64 {
    0.2126 * linear(red) + 0.7152 * linear(green) + 0.0722 * linear(blue)
}

/// Whether black has more contrast to `background` than white.
fn is_light(background: Rgb) -> bool {
    luminance(background) > 0.179
}

static THEME: std::sync::OnceLock<Theme> = std::sync::OnceLock::new();

/// Select the TUI palette once, before the first draw. `background` asks the
/// terminal for its colour, which takes time, and is only called if it matters.
pub fn set_theme(name: &str, background: impl FnOnce() -> Option<Rgb>) {
    let _ = THEME.set(Theme::for_terminal(name, background, |it| {
        std::env::var(it).ok()
    }));
}

fn theme() -> Theme {
    #[cfg(test)]
    if let Some(theme) = TEST_THEME.get() {
        return theme;
    }
    *THEME.get_or_init(Theme::dark)
}

#[cfg(test)]
thread_local! {
    /// The theme of one test: `THEME` is shared by all of them.
    static TEST_THEME: std::cell::Cell<Option<Theme>> = const { std::cell::Cell::new(None) };
}

/// Run `check` once with each theme, which it gets the name of.
#[cfg(test)]
pub(super) fn in_every_theme(mut check: impl FnMut(&str)) {
    for (name, theme) in [
        ("dark", Theme::dark()),
        ("light", Theme::light()),
        ("mono", Theme::mono()),
    ] {
        TEST_THEME.set(Some(theme));
        check(name);
    }
    TEST_THEME.set(None);
}

/// The variables of a terminal that a test pretends to be in, with their values.
#[cfg(test)]
type Variables = &'static [(&'static str, &'static str)];

/// Terminals that show too few colours to mix any.
#[cfg(test)]
const WITHOUT_SHADES: [(&str, Variables); 3] = [
    ("few colours", &[("TERM", "xterm-256color")]),
    (
        "Screen",
        &[
            ("COLORTERM", "truecolor"),
            ("TERM", "screen.xterm-256color"),
            ("STY", "4711.ttys001.mac"),
        ],
    ),
    // Through `ssh`.
    ("Screen elsewhere", &[("TERM", "screen.xterm-ghostty")]),
];

#[cfg(test)]
fn variable(variables: Variables) -> impl Fn(&str) -> Option<String> {
    move |name| {
        let (_, value) = variables.iter().find(|(it, _)| *it == name)?;
        Some((*value).to_string())
    }
}

/// Run `check` with each theme as it is in each terminal that shows too few colours to mix any.
#[cfg(test)]
pub(super) fn without_shades(mut check: impl FnMut(&str)) {
    for (terminal, variables) in WITHOUT_SHADES {
        for name in ["dark", "light", "mono"] {
            let background = || panic!("nobody has to ask the terminal");
            let theme = Theme::for_terminal(name, background, variable(variables));
            TEST_THEME.set(Some(theme));
            check(&format!("{name} without shades, {terminal}"));
        }
    }
    TEST_THEME.set(None);
}

/// Which of its 16 colours GNU Screen 4.0, which macOS has, shows for one of 256.
#[cfg(test)]
pub(super) fn in_16_colors(index: u8) -> u8 {
    match index {
        ..16 => index,
        16 | 236 => 0,
        94 | 124 => 1,
        25 => 4,
        23 => 6,
        247 | 248 => 7,
        102 | 240 | 242 | 243 => 8,
        210 | 215 => 9,
        75 => 12,
        80 => 14,
        231 | 252 => 15,
        _ => panic!("try out what it does with {index}"),
    }
}

pub(super) fn text() -> Style {
    Style::new().fg(theme().text)
}

pub(super) fn dimmed() -> Style {
    theme().dimmed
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

pub(super) fn landed_bg() -> Color {
    theme().landed_bg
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

/// For the part of a progress bar that is not done, on a card that is selected or not.
pub(super) fn bar_rest(selected: bool) -> Color {
    let theme = theme();
    match (theme.has_shades, selected) {
        (true, false) => theme.muted_border,
        (true, true) => theme.selected_border,
        (false, false) => theme.plain_bar.rest,
        (false, true) => theme.plain_bar.selected_rest,
    }
}

/// For a cell of a progress bar, with the light on it as bright as `light`, from 0 to 1. What is
/// done has the colour of the `priority`, and the light makes it stand out more from the
/// background. On the rest, that colour shines through.
pub(super) fn bar_color(is_done: bool, selected: bool, priority: u8, light: f64) -> Color {
    let theme = theme();
    let index = priority_index(priority);
    if theme.has_shades {
        let color = theme.priorities[index];
        return if is_done {
            mixed(color, theme.glow, light * 0.75)
        } else {
            mixed(bar_rest(selected), color, light * 0.8)
        };
    }
    let bar = theme.plain_bar;
    let [still, beside, middle] = if is_done {
        [bar.done[index], bar.done_beside, bar.done_middle]
    } else {
        [bar_rest(selected), bar.rest_beside, bar.rest_middle[index]]
    };
    match light {
        0.6.. => middle,
        0.2.. => beside,
        _ => still,
    }
}

/// `from` with a `part` of `to` in it, from 0 to 1. What the terminal decides cannot be mixed.
fn mixed(from: Color, to: Color, part: f64) -> Color {
    let (Color::Rgb(r, g, b), Color::Rgb(to_r, to_g, to_b)) = (from, to) else {
        return from;
    };
    let mix = |from: u8, to: u8| {
        let (from, to) = (f64::from(from), f64::from(to));
        (from + (to - from) * part).round() as u8
    };
    Color::Rgb(mix(r, to_r), mix(g, to_g), mix(b, to_b))
}

pub(super) fn red() -> Color {
    theme().red
}

pub(super) fn yellow() -> Color {
    theme().yellow
}

pub(super) fn green() -> Color {
    theme().green
}

pub(super) fn cyan() -> Color {
    theme().cyan
}

pub(super) fn gray() -> Color {
    theme().gray
}

/// Those that the board gives to Machines by itself. More names to choose from leave them as they
/// are, or Machines would get other colours.
pub(super) fn machine_colors() -> [Color; 6] {
    let theme = theme();
    let [cyan, sky, blue, violet, lavender, pink, ..] = theme.named;
    let named = [cyan, sky, blue, violet, lavender, pink];
    theme.unchosen.unwrap_or(named)
}

/// What a theme shows for a colour that the human has chosen for a Machine. `None` if it only has
/// the colours of the terminal and cannot show this one.
pub(super) fn chosen_machine_color(chosen: MachineColor) -> Option<Color> {
    let theme = theme();
    match chosen {
        MachineColor::Named(name) => Some(theme.named[name as usize]),
        MachineColor::Rgb(red, green, blue) => {
            let shows_any = theme.unchosen.is_none();
            shows_any.then_some(Color::Rgb(red, green, blue))
        }
    }
}

/// For the priority of an item, from 1 to 5. A Machine Priority has no colour.
pub(super) fn priority_color(priority: u8) -> Color {
    theme().priorities[priority_index(priority)]
}

fn priority_index(priority: u8) -> usize {
    usize::from(priority.clamp(1, 5)) - 1
}

pub(super) fn status_color(status: Status) -> Color {
    match status {
        Status::Backlog => gray(),
        Status::Ready => cyan(),
        Status::InProgress => green(),
        Status::Blocked => red(),
        Status::Review => yellow(),
        Status::Done => theme().blue,
        Status::Cancelled => muted_text(),
    }
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::style::{Color, Modifier};

    use super::{
        TEST_THEME, Theme, Variables, accent, bar_color, bar_rest, chosen_machine_color, green,
        hint_text, in_16_colors, in_every_theme, is_light, landed_bg, machine_colors, muted_border,
        muted_text, on_accent, priority_color, red, selection_bg, shows_all_colors, status_color,
        variable, without_shades, yellow,
    };
    use crate::domain::machine_color::ColorName;
    use crate::domain::{
        Completion, CurrentRework, ItemEvent, MachineColor, Rework, ReworkBy, ReworkKind, Status,
        Steps, valid_machine_colors,
    };
    use crate::tui::app::{
        BoardColumn, BoardView, ItemDetailView, Modal, NewItemField, NewItemForm, PlannerPreview,
        SprintForm, SprintMode,
    };
    use crate::tui::ui::board::tests::busy_card;
    use crate::tui::ui::machines::machine_color;
    use crate::tui::ui::modal_hints::tests::{MODALS, opened};
    use crate::tui::ui::selection_tests::selection_lists;
    use crate::tui::ui::test_support::*;
    use crate::tui::ui::{StatusText, draw};

    /// The background of Tokyo Night, for which the dark theme is made.
    const NIGHT: Color = Color::Rgb(0x1a, 0x1b, 0x26);
    /// That of its Day variant, for the light theme. Few light terminals are darker,
    /// and on lighter ones dark text has more contrast.
    const DAY: Color = Color::Rgb(0xe1, 0xe2, 0xe7);

    /// What `color` looks like. Of the 256 colours, terminals agree on all but the first 16.
    fn rgb(color: Color) -> [u8; 3] {
        let level = |step: u8| if step == 0 { 0 } else { 55 + 40 * step };
        match color {
            Color::Rgb(red, green, blue) => [red, green, blue],
            Color::Indexed(index @ 16..=231) => {
                let step = index - 16;
                [step / 36, step / 6 % 6, step % 6].map(level)
            }
            Color::Indexed(index @ 232..) => [8 + 10 * (index - 232); 3],
            _ => panic!("the terminal decides what {color} looks like"),
        }
    }

    fn luminance(color: Color) -> f64 {
        super::luminance(rgb(color).into())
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
    fn the_dark_theme_is_readable_on_its_background() {
        let black_on_white = contrast(Color::Rgb(0, 0, 0), Color::Rgb(255, 255, 255));
        assert!((black_on_white - 21.0).abs() < 0.001, "{black_on_white}");

        let theme = Theme::dark();
        for (name, color) in [
            ("accent", theme.accent),
            ("hint_key", theme.hint_key),
            ("hint_text", theme.hint_text),
            ("muted_text", theme.muted_text),
        ] {
            let contrast = contrast(color, NIGHT);
            assert!(contrast >= 4.5, "{name}: {contrast:.2}");
        }
        // All of it is on cards, which can be selected.
        let on_cards = theme.named.into_iter().chain(theme.priorities);
        for color in on_cards.chain([theme.accent, theme.muted_text]) {
            for background in [NIGHT, theme.selection_bg, theme.landed_bg] {
                let contrast = contrast(color, background);
                assert!(contrast >= 4.5, "{color} on {background}: {contrast:.2}");
            }
        }
        assert!(contrast(theme.selected_border, theme.selection_bg) >= 3.0);
        assert!(contrast(theme.muted_border, theme.landed_bg) >= 3.0);
        let border = contrast(theme.muted_border, NIGHT);
        assert!(border >= 3.0, "{border:.2}");
        assert!(border < contrast(theme.accent, NIGHT), "{border:.2}");
    }

    #[test]
    fn the_light_theme_is_readable_on_its_background() {
        // Without `..`, so that a new colour has to be added here.
        let Theme {
            text,
            accent,
            on_accent,
            selection_bg,
            landed_bg,
            glow,
            has_shades: _,
            // `the_light_shows_on_every_card_and_leaves_the_bar_readable` checks these.
            plain_bar: _,
            hint_key,
            hint_text,
            muted_text,
            muted_border,
            selected_border,
            dimmed,
            red,
            yellow,
            green,
            cyan,
            blue,
            gray,
            named,
            unchosen,
            priorities,
        } = Theme::light();
        assert_eq!(unchosen, None, "they are the first of `named`");
        let dimmed = dimmed.fg.expect("a colour for finished items");
        for (name, color) in [
            ("text", text),
            ("accent", accent),
            ("glow", glow),
            ("hint_key", hint_key),
            ("hint_text", hint_text),
            ("muted_text", muted_text),
            ("dimmed", dimmed),
            ("red", red),
            ("yellow", yellow),
            ("green", green),
            ("cyan", cyan),
            ("blue", blue),
            ("gray", gray),
        ]
        .into_iter()
        .chain(named.map(|color| ("a machine", color)))
        .chain(priorities.map(|color| ("a priority", color)))
        {
            for background in [DAY, selection_bg, landed_bg] {
                let contrast = contrast(color, background);
                assert!(contrast >= 4.5, "{name} on {background}: {contrast:.2}");
            }
        }
        assert!(contrast(on_accent, accent) >= 4.5);
        assert!(contrast(selected_border, selection_bg) >= 3.0);
        assert!(contrast(muted_border, landed_bg) >= 3.0);
        let border = contrast(muted_border, DAY);
        assert!(border >= 3.0, "{border:.2}");
        assert!(border < contrast(accent, DAY), "{border:.2}");
    }

    /// Where OKLab has `color`: how light it is, from 0 to 1, and two axes for its hue.
    fn oklab(color: Color) -> [f64; 3] {
        let [r, g, b] = rgb(color).map(super::linear);
        let [l, m, s] = [
            0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b,
            0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b,
            0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b,
        ]
        .map(f64::cbrt);
        [
            0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
            1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
            0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
        ]
    }

    /// How different two colours look: their distance in OKLab, in which equal steps look equal.
    fn apart(one: Color, other: Color) -> f64 {
        let (one, other) = (oklab(one), oklab(other));
        let squares = (0..3).map(|axis| (one[axis] - other[axis]).powi(2));
        squares.sum::<f64>().sqrt()
    }

    /// What `apart` has to be for colours of Machines.
    ///
    /// Areas that touch each other just look different at 0.02, which is also where CSS Color 4
    /// draws the line. The name of a Machine is made of thin letters, and the next one is on another
    /// card, so this asks for more than three times as much. Much more is not possible: what can be
    /// read on a light background is dark, and 16 names and three states have to share that. The
    /// nearest two of the colours that the board gives by itself, `blue` and `violet` in the dark
    /// theme, are 0.084 apart.
    const CLEARLY_APART: f64 = 0.07;

    /// Red, yellow and green say how an item is doing.
    #[test]
    fn every_colour_of_a_machine_looks_different_from_the_others_and_from_a_state() {
        let black_and_white = apart(Color::Rgb(0, 0, 0), Color::Rgb(255, 255, 255));
        assert!((black_and_white - 1.0).abs() < 0.001, "{black_and_white}");
        let [lightness, a, b] = oklab(Color::Rgb(255, 0, 0));
        for (is, expected) in [(lightness, 0.628), (a, 0.225), (b, 0.126)] {
            assert!((is - expected).abs() < 0.001, "{is}, not {expected}");
        }

        let (dark, light) = (Theme::dark(), Theme::light());
        // In the dark theme, the terminal decides what the states look like. These are the ones of
        // Tokyo Night, for which the theme is made.
        let states_of_night = [
            Color::Rgb(0xf7, 0x76, 0x8e),
            Color::Rgb(0xe0, 0xaf, 0x68),
            Color::Rgb(0x9e, 0xce, 0x6a),
        ];
        for (theme, named, states) in [
            ("dark", dark.named, states_of_night),
            ("light", light.named, [light.red, light.yellow, light.green]),
        ] {
            let states = ["red", "yellow", "green"].into_iter().zip(states);
            let mut others: Vec<(&str, Color)> = states.collect();
            for (name, color) in ColorName::ALL.map(ColorName::as_str).into_iter().zip(named) {
                for (other, like) in &others {
                    let apart = apart(color, *like);
                    let what = format!("{theme}: {name} and {other}, {apart:.3}");
                    assert!(apart >= CLEARLY_APART, "{what}");
                }
                others.push((name, color));
            }
        }
    }

    #[test]
    fn the_colours_of_the_terminal_for_machines_are_not_those_of_a_state() {
        let theme = Theme::mono();
        let unchosen = theme.unchosen.expect("those of the terminal");
        for (index, color) in unchosen.into_iter().enumerate() {
            assert!(!unchosen[..index].contains(&color), "{color}");
        }
        let states = [Color::Red, Color::Yellow, Color::Green];
        let light = [Color::LightRed, Color::LightYellow, Color::LightGreen];
        for color in unchosen.into_iter().chain(theme.named) {
            assert!(
                !states.contains(&color) && !light.contains(&color),
                "{color}"
            );
        }
        // It is hard to read on a dark background.
        assert!(!theme.named.contains(&Color::Blue));
    }

    /// Each theme has them in the order of `ColorName`.
    #[test]
    fn every_name_of_a_colour_has_one_in_every_theme() {
        let of = |name| chosen_machine_color(MachineColor::Named(name)).expect("a colour");
        in_every_theme(|theme| {
            let named = ColorName::ALL.map(of);
            assert_eq!(named, super::theme().named, "{theme}");
            if theme != "mono" {
                assert_eq!(named[..6], machine_colors(), "{theme}");
            }
        });
        for (theme, expected) in [
            (
                Theme::dark(),
                [0x2ee2fa, 0xa98bfb, 0xfb68ea, 0x38d1c2, 0xd3d8e4],
            ),
            (
                Theme::light(),
                [0x1f566b, 0x6a10d8, 0x8a0a86, 0x054740, 0x45454a],
            ),
        ] {
            TEST_THEME.set(Some(theme));
            let some = [
                ColorName::Cyan,
                ColorName::Violet,
                ColorName::Pink,
                ColorName::Teal,
                ColorName::Silver,
            ];
            assert_eq!(some.map(of), expected.map(from_number));
        }
        TEST_THEME.set(None);
    }

    fn from_number(rgb: u32) -> Color {
        let [_, red, green, blue] = rgb.to_be_bytes();
        Color::Rgb(red, green, blue)
    }

    /// A colour for each of the seven Machines, in the order of their names.
    type OfSeven = [Color; 7];

    const SEVEN: [&str; 7] = ["air", "builder", "m4-pro", "mini", "studio", "vps", "work"];

    /// What the version before the colours could be chosen has shown, in each theme.
    fn before(theme: &str) -> OfSeven {
        match theme {
            "dark" => [
                0x4daccb, 0x6c9cff, 0xdfb0ff, 0xa98bfb, 0xfb68ea, 0x2ee2fa, 0x6c9cff,
            ]
            .map(from_number),
            "light" => [
                0x0050b8, 0x1c1c8f, 0x5b3a6e, 0x6a10d8, 0x8a0a86, 0x1f566b, 0x1c1c8f,
            ]
            .map(from_number),
            _ => [
                Color::Blue,
                Color::Magenta,
                Color::LightBlue,
                Color::LightCyan,
                Color::LightMagenta,
                Color::Cyan,
                Color::Magenta,
            ],
        }
    }

    /// What the seven have on a board whose settings say this.
    fn shown_with(settings: &str) -> OfSeven {
        let config: crate::config::Config = toml::from_str(settings).expect("config");
        let view = BoardView {
            machines: SEVEN.map(str::to_string).into(),
            machine_colors: valid_machine_colors(&config.machine_colors()),
            ..sample_view()
        };
        SEVEN.map(|name| machine_color(&view, name))
    }

    #[test]
    fn a_machine_without_a_chosen_colour_keeps_the_one_it_had() {
        in_every_theme(|theme| {
            let before = before(theme);
            assert_eq!(shown_with(""), before, "{theme}");
            assert_eq!(shown_with("[machines.mini]\nalias = \"M4\"\n"), before);
            // `mini` and `vps` leave theirs, and nobody takes them.
            let chosen = "[machines.mini]\ncolor = \"pink\"\n[machines.vps]\ncolor = \"Pink\"\n\
                          [machines.elsewhere]\ncolor = \"sky\"\n";
            let mut expected = before;
            let pink = chosen_machine_color(MachineColor::Named(ColorName::Pink));
            expected[3] = pink.expect("a colour");
            // Two may have the same.
            expected[5] = expected[3];
            assert_eq!(shown_with(chosen), expected, "{theme}");
        });
    }

    #[test]
    fn a_number_is_shown_as_it_is_unless_all_colours_are_those_of_the_terminal() {
        in_every_theme(|theme| {
            let mut expected = before(theme);
            if theme != "mono" {
                expected[3] = Color::Rgb(0x12, 0xab, 0xef);
            }
            let shown = shown_with("[machines.mini]\ncolor = \"#12ABef\"\n");
            assert_eq!(shown, expected, "{theme}");
        });
    }

    #[test]
    fn every_priority_has_a_colour_of_its_own() {
        in_every_theme(|theme| {
            let colors = [1, 2, 3, 4, 5].map(priority_color);
            for (index, color) in colors.into_iter().enumerate() {
                assert!(!colors[..index].contains(&color), "{theme}: {color}");
                let states = [red(), yellow(), green()];
                assert!(!states.contains(&color), "{theme}: {color}");
            }
        });
        // The reader has to tell the next one from it at a glance.
        for theme in [Theme::dark(), Theme::light()] {
            for pair in theme.priorities.windows(2) {
                let [Color::Rgb(r1, g1, b1), Color::Rgb(r2, g2, b2)] = *pair else {
                    panic!("{pair:?}");
                };
                let differences = [r1.abs_diff(r2), g1.abs_diff(g2), b1.abs_diff(b2)];
                let most = differences.into_iter().max();
                assert!(most >= Some(0x28), "{pair:?}");
            }
        }
    }

    /// The part that is done from the one that is not, and that from what is behind it.
    #[test]
    fn both_parts_of_a_progress_bar_stand_out_on_every_card() {
        in_every_theme(|theme| {
            for selected in [false, true] {
                let rest = bar_rest(selected);
                let done = [1, 2, 3, 4, 5].map(priority_color);
                assert!(!done.contains(&rest), "{theme}, selected: {selected}");
                assert!(!selected || rest != selection_bg(), "{theme}");
            }
            assert_eq!(bar_rest(false), muted_border(), "{theme}");
        });
    }

    #[test]
    fn the_light_mixes_the_colours_of_the_bar() {
        // In the dark theme, S-1 with P2 is orange, and the rest of its bar is grey.
        let colors = |is_done, light| bar_color(is_done, false, 2, light);
        in_every_theme(|theme| {
            assert_eq!(colors(true, 0.0), priority_color(2), "{theme}");
            assert_eq!(colors(false, 0.0), bar_rest(false), "{theme}");
            let selected = bar_color(false, true, 2, 0.0);
            assert_eq!(selected, bar_rest(true), "{theme}");
        });
        // Three quarters of the way to white, and four fifths of that to orange.
        TEST_THEME.set(Some(Theme::dark()));
        assert_eq!(colors(true, 1.0), Color::Rgb(255, 233, 213));
        assert_eq!(colors(true, 0.5), Color::Rgb(255, 199, 150));
        assert_eq!(colors(false, 1.0), Color::Rgb(227, 157, 102));
        // On a light background to black.
        TEST_THEME.set(Some(Theme::light()));
        assert_eq!(colors(true, 1.0), Color::Rgb(35, 15, 0));
        TEST_THEME.set(None);
    }

    /// Without shades it has two steps, and the bar has only colours that such a terminal knows.
    #[test]
    fn the_light_shows_on_every_card_and_leaves_the_bar_readable() {
        let check = |theme: &str| {
            let has_shades = !theme.contains("without") && theme != "mono";
            for priority in 1..=5 {
                for (is_done, selected) in
                    [(true, false), (true, true), (false, false), (false, true)]
                {
                    let light = |light| bar_color(is_done, selected, priority, light);
                    let mut colors: Vec<Color> =
                        (0..=20).map(|it| light(f64::from(it) / 20.0)).collect();
                    colors.dedup();
                    let what = format!("{theme}, P{priority}, {is_done}, {selected}: {colors:?}");
                    assert!(colors.len() > 1, "{what}");
                    let is_rgb = |color: &Color| matches!(color, Color::Rgb(..));
                    assert!(colors.iter().all(|it| is_rgb(it) == has_shades), "{what}");
                    let (still, middle) = (light(0.0), light(1.0));
                    if !has_shades {
                        assert!(colors.len() <= 3, "{what}");
                        assert_ne!(still, middle, "{what}");
                    }
                    if theme.starts_with("mono") {
                        continue;
                    }
                    if !has_shades {
                        let few = [still, middle].map(|color| match color {
                            Color::Indexed(index) => in_16_colors(index),
                            _ => panic!("Screen does not show {color}"),
                        });
                        assert_ne!(few[0], few[1], "{what}");
                    }
                    let backgrounds = match (selected, theme.starts_with("dark")) {
                        (true, _) => vec![selection_bg()],
                        (false, true) => vec![NIGHT, landed_bg()],
                        (false, false) => vec![DAY, landed_bg()],
                    };
                    for background in backgrounds {
                        for color in &colors {
                            let contrast = contrast(*color, background);
                            assert!(contrast >= 3.0, "{what}: {color}, {contrast:.2}");
                        }
                    }
                    let most = colors.iter().map(|it| contrast(*it, still));
                    let most = most.fold(1.0, f64::max);
                    assert!(most >= 1.3, "{what}: {most:.2}");
                    // Its middle has another hue if it is not that much brighter or darker.
                    let [one, other] = [still, middle].map(rgb);
                    let apart = (0..3).map(|it| one[it].abs_diff(other[it])).max();
                    let is_clear = contrast(middle, still) >= 1.3 || apart >= Some(0x40);
                    assert!(is_clear, "{what}");
                }
            }
        };
        in_every_theme(check);
        without_shades(check);
    }

    #[test]
    fn a_terminal_says_whether_it_shows_all_colours() {
        const TRUECOLOR: (&str, &str) = ("COLORTERM", "truecolor");
        const STY: (&str, &str) = ("STY", "4711.ttys001.mac");
        const TMUX: (&str, &str) = ("TMUX", "/tmp/tmux-501/default,4711,0");
        let all: [Variables; 8] = [
            &[TRUECOLOR, ("TERM", "xterm-256color")],
            &[("COLORTERM", "24bit"), ("TERM", "xterm")],
            // An empty one is as good as none.
            &[TRUECOLOR, ("TERM", "xterm-256color"), ("STY", "")],
            // Through `ssh`.
            &[("TERM", "xterm-ghostty")],
            &[("TERM", "xterm-kitty")],
            &[("TERM", "tmux-direct")],
            &[TRUECOLOR, ("TERM", "tmux-256color"), TMUX],
            &[TRUECOLOR, ("TERM", "screen-256color"), TMUX],
        ];
        for variables in all {
            assert!(shows_all_colors(variable(variables)), "{variables:?}");
        }
        let few: [Variables; 11] = [
            &[],
            &[("TERM", "xterm-256color")],
            &[("COLORTERM", "yes"), ("TERM", "xterm")],
            &[TRUECOLOR, ("TERM", "screen.xterm-256color"), STY],
            &[TRUECOLOR, ("TERM", "screen"), STY],
            // `term` in `.screenrc` can be anything.
            &[TRUECOLOR, ("TERM", "xterm-256color"), STY],
            &[("TERM", "screen.xterm-ghostty"), STY],
            // From there through `ssh`, which can be set up to pass on `COLORTERM`.
            &[("TERM", "screen.xterm-kitty")],
            &[TRUECOLOR, ("TERM", "screen-256color")],
            // One of the two is in the other, so Screen gets all of it either way.
            &[TRUECOLOR, ("TERM", "tmux-256color"), STY, TMUX],
            &[TRUECOLOR, ("TERM", "screen.tmux-256color"), STY, TMUX],
        ];
        for variables in few {
            assert!(!shows_all_colors(variable(variables)), "{variables:?}");
        }
    }

    /// A card that has just come from another column is not taken for the selected one.
    #[test]
    fn what_has_landed_does_not_look_selected() {
        in_every_theme(|theme| assert_ne!(landed_bg(), selection_bg(), "{theme}"));
    }

    /// A board with an item in every column, and as much on it as possible.
    fn busy_board() -> BoardView {
        let mut board = busy_card();
        board.items[0].machine = Some("mini".to_string());
        let item = board.items[0].clone();
        board.marked.insert(item.key.clone());
        board.show_details = true;
        board.show_cancelled = true;
        board.show_archived = true;
        board.product_goal = Some("plan a sprint".to_string());
        board.your_turns.insert(item.key.clone());
        board.error(StatusText::verbatim("it failed"));
        for status in Status::ALL {
            let mut item = item.clone();
            item.id = board.items.len() as i64 + 1;
            item.key = format!("S-{}", item.id);
            item.status = status;
            board.items.push(item);
        }
        for item in &board.items {
            if matches!(item.status, Status::InProgress | Status::Blocked) {
                board.reworks.insert(
                    item.id,
                    CurrentRework {
                        latest: Rework {
                            at: "2026-12-31T09:00:00Z".to_string(),
                            by: ReworkBy::AutomaticReview,
                            kind: Some(ReworkKind::Review),
                            agent_kind: Some("claude".to_string()),
                            reason: "缺少测试\n第二行".to_string(),
                        },
                        count: 2,
                    },
                );
            }
        }
        board
    }

    /// Check all that `view` shows on a light terminal. Going through the cells also
    /// finds text without a colour from the theme, and colours that do not go together.
    fn assert_readable(name: &str, view: &BoardView) {
        let mut terminal = Terminal::new(TestBackend::new(160, 50)).expect("terminal");
        terminal.draw(|frame| draw(frame, view)).expect("draw");
        for cell in terminal.backend().buffer().content() {
            let symbol = cell.symbol();
            if symbol.trim().is_empty() {
                continue;
            }
            let background = if cell.bg == Color::Reset {
                DAY
            } else {
                cell.bg
            };
            // Frames, and the lines of the charts.
            let is_line = symbol
                .starts_with(|it| matches!(it, '\u{2500}'..='\u{257f}' | '\u{2800}'..='\u{28ff}'));
            let needed = if is_line { 3.0 } else { 4.5 };
            let contrast = contrast(cell.fg, background);
            assert!(contrast >= needed, "{symbol} in {name}: {contrast:.2}");
            assert!(!cell.modifier.contains(Modifier::DIM), "{symbol} in {name}");
        }
    }

    #[test]
    fn everything_on_a_light_screen_is_readable() {
        TEST_THEME.set(Some(Theme::light()));
        let mut board = busy_board();
        for column in 0..board.columns().len() {
            board.selected_col = column;
            assert_readable(&format!("column {column}"), &board);
        }
        for modal in MODALS {
            assert_readable(&format!("{modal:?}"), &opened(modal));
        }
        // The texts of a selected entry keep their colours, on another background.
        for mut list in selection_lists() {
            for index in 0..list.texts.len() {
                list.select(index);
                assert_readable(&format!("{:?}, entry {index}", list.modal), &list.view);
            }
        }
        TEST_THEME.set(None);
    }

    /// The busy board with everything that the cards of an expanded column can show.
    fn expanded_board() -> BoardView {
        let mut board = busy_board();
        board.show_details = false;
        for item in &mut board.items {
            item.description = Some("**read** the `board` carefully".to_string());
            item.labels = vec!["ui".to_string()];
            item.acceptance = Some("- one\n- two".to_string());
            item.completed_at = Some("2026-12-31T10:26:00Z".to_string());
            board.steps.insert(item.id, Steps { done: 1, total: 3 });
            board.completions.insert(
                item.id,
                Completion::Reported {
                    event_id: 7,
                    at: "2026-12-31T10:26:00Z".to_string(),
                    summary: "done **well**".to_string(),
                },
            );
            if item.column() == Status::Blocked {
                board.blocked_reasons.insert(
                    item.id,
                    ItemEvent {
                        id: 7,
                        item_id: item.id,
                        at: "2026-12-31T09:00:00Z".to_string(),
                        kind: "agent_sync".to_string(),
                        from_status: Some(Status::InProgress),
                        to_status: Some(Status::Blocked),
                        note: Some("agent blocked".to_string()),
                        edit: None,
                        extra_changes: None,
                        rework: None,
                    },
                );
            }
        }
        board.refresh_card_more();
        board
    }

    #[test]
    fn everything_on_a_light_screen_is_readable_in_an_expanded_column() {
        TEST_THEME.set(Some(Theme::light()));
        let mut board = expanded_board();
        for column in 0..board.columns().len() {
            board.selected_col = column;
            board.expand_column(column);
            assert_readable(&format!("expanded column {column}"), &board);
        }
        TEST_THEME.set(None);
    }

    #[test]
    fn an_expanded_card_is_readable_in_dark_and_mono() {
        in_every_theme(|theme| {
            let mut board = expanded_board();
            for column in 0..board.columns().len() {
                board.selected_col = column;
                board.expand_column(column);
                let kind = board.columns()[column];
                let mut terminal = Terminal::new(TestBackend::new(160, 50)).expect("terminal");
                terminal.draw(|frame| draw(frame, &board)).expect("draw");
                let buffer = terminal.backend().buffer();
                let text: String = buffer.content().iter().map(|cell| cell.symbol()).collect();
                let expected = match kind {
                    BoardColumn::Status(Status::Backlog | Status::Ready | Status::Cancelled) => {
                        Some("description: read the board carefully")
                    }
                    BoardColumn::Status(Status::InProgress) => Some("step 2 of 3"),
                    BoardColumn::Status(Status::Blocked) => Some("blocked: agent blocked"),
                    BoardColumn::Status(Status::Review | Status::Done) => Some("report: done well"),
                    BoardColumn::Archived => None,
                };
                if let Some(expected) = expected {
                    assert!(
                        text.contains(expected),
                        "{theme}, column {column}: {expected} missing"
                    );
                }
                if kind == BoardColumn::Status(Status::Done) {
                    assert!(text.contains("completed: "), "{theme}: done time missing");
                }
                for cell in buffer.content() {
                    let symbol = cell.symbol();
                    if symbol.trim().is_empty() {
                        continue;
                    }
                    match theme {
                        "mono" => assert!(
                            !matches!(cell.fg, Color::Rgb(..))
                                && !matches!(cell.bg, Color::Rgb(..)),
                            "{symbol} in mono: {:?} on {:?}",
                            cell.fg,
                            cell.bg
                        ),
                        "dark" => {
                            let background = if cell.bg == Color::Reset {
                                NIGHT
                            } else {
                                cell.bg
                            };
                            if matches!(cell.fg, Color::Rgb(..)) {
                                let is_line = symbol.starts_with(|it| {
                                    matches!(it, '\u{2500}'..='\u{257f}' | '\u{2800}'..='\u{28ff}')
                                });
                                let needed = if is_line { 3.0 } else { 4.5 };
                                let contrast = contrast(cell.fg, background);
                                assert!(
                                    contrast >= needed,
                                    "{symbol} in dark, column {column}: {contrast:.2}"
                                );
                            }
                        }
                        _ => {}
                    }
                }
            }
        });
    }

    #[test]
    fn the_lines_of_the_burndown_differ_in_every_theme() {
        let view = opened(Modal::Burndown);
        in_every_theme(|theme| {
            let [remaining, scope, ideal] =
                ["⠤●⠤", "⠤◇⠤", "⠄ ⠄"].map(|swatch| color_of(&view, swatch));
            let differ = remaining != scope && scope != ideal && ideal != remaining;
            assert!(differ, "{theme}");
            // The cumulative flow has a colour for work that is done.
            let done = status_color(Status::Done);
            let is_free = [remaining, scope, ideal].iter().all(|color| *color != done);
            assert!(is_free, "{theme}");
        });
    }

    #[test]
    fn the_default_theme_follows_the_background() {
        let light = Theme::light().accent;
        let dark = Theme::dark().accent;
        let never = || panic!("nobody has to ask the terminal");
        for (name, accent) in [
            ("dark", dark),
            ("light", light),
            (" Light ", light),
            ("mono", Theme::mono().accent),
            ("monochrome", Theme::mono().accent),
        ] {
            assert_eq!(Theme::choose(name, never).accent, accent, "{name}");
        }
        for name in ["default", "tokyo-night"] {
            for (background, accent) in [
                (None, dark),
                (Some((0x1a, 0x1b, 0x26)), dark),
                (Some((0xe1, 0xe2, 0xe7)), light),
            ] {
                let theme = Theme::choose(name, || background);
                assert_eq!(theme.accent, accent, "{name}, {background:?}");
            }
        }
    }

    #[test]
    fn a_background_is_light_if_black_is_easier_to_read_on_it() {
        // White, Solarized Light, Gruvbox Light and Catppuccin Latte.
        for background in [
            (0xff, 0xff, 0xff),
            (0xfd, 0xf6, 0xe3),
            (0xfb, 0xf1, 0xc7),
            (0xef, 0xf1, 0xf5),
        ] {
            assert!(is_light(background), "{background:?}");
        }
        // Black, Solarized Dark, Nord and One Dark.
        for background in [
            (0x00, 0x00, 0x00),
            (0x00, 0x2b, 0x36),
            (0x2e, 0x34, 0x40),
            (0x28, 0x2c, 0x34),
        ] {
            assert!(!is_light(background), "{background:?}");
        }
    }

    #[test]
    fn mono_leaves_every_colour_to_the_terminal() {
        // Without `..`, so that a new colour has to be added here.
        let Theme {
            text,
            accent,
            on_accent,
            selection_bg,
            landed_bg,
            glow,
            has_shades: _,
            // `the_light_shows_on_every_card_and_leaves_the_bar_readable` checks these.
            plain_bar: _,
            hint_key,
            hint_text,
            muted_text,
            muted_border,
            selected_border,
            dimmed,
            red,
            yellow,
            green,
            cyan,
            blue,
            gray,
            named,
            unchosen,
            priorities,
        } = Theme::mono();
        assert_eq!(dimmed.fg, None);
        for color in [
            text,
            accent,
            on_accent,
            selection_bg,
            landed_bg,
            glow,
            hint_key,
            hint_text,
            muted_text,
            muted_border,
            selected_border,
            red,
            yellow,
            green,
            cyan,
            blue,
            gray,
        ]
        .into_iter()
        .chain(named)
        .chain(unchosen.expect("those of Machines without a chosen one"))
        .chain(priorities)
        {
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

        let footer = color_of(&board, "Quit");
        assert_eq!(footer, hint_text());
        let new_item = BoardView {
            new_item: Some(NewItemForm::default()),
            ..sample_view()
        };
        let sprint = BoardView {
            sprint_form: Some(SprintForm::new(14, SprintMode::StartNow)),
            ..sample_view()
        };
        for form in [new_item, sprint] {
            assert_eq!(color_of(&form, "FIELD"), muted_text());
            assert_eq!(color_of(&form, "VALUE"), muted_text());
            assert_eq!(color_of(&form, "Cancel"), footer);
        }
        let help = BoardView {
            help_open: true,
            ..sample_view()
        };
        assert_eq!(color_of(&help, "Close"), footer);
        let detail = BoardView {
            item_detail: Some(ItemDetailView {
                item: board.items[0].clone(),
                events: Vec::new(),
                scroll: Default::default(),
            }),
            ..sample_view()
        };
        assert_eq!(color_of(&detail, "(none)"), muted_text());
        assert_eq!(color_of(&detail, "Refresh"), footer);
    }

    #[test]
    fn a_priority_has_its_colour_wherever_an_item_shows_it() {
        let board = |priority| {
            let mut board = sample_view();
            board.selected_col = 1;
            board.items[0].priority = priority;
            board
        };
        let form = |priority, field| NewItemForm {
            priority,
            field,
            ..NewItemForm::default()
        };
        in_every_theme(|theme| {
            for priority in 1..=5 {
                let panel = BoardView {
                    show_details: true,
                    ..board(priority)
                };
                let detail = BoardView {
                    item_detail: Some(ItemDetailView {
                        item: panel.items[0].clone(),
                        events: Vec::new(),
                        scroll: Default::default(),
                    }),
                    ..board(priority)
                };
                let plan = format!(r#"{{"items":[{{"title":"One","priority":{priority}}}]}}"#);
                let preview = BoardView {
                    planner_open: true,
                    planner_preview: Some(PlannerPreview {
                        plan: crate::service::parse_plan(&plan, 14).expect("plan"),
                        warnings: Vec::new(),
                        scroll: Default::default(),
                    }),
                    ..board(priority)
                };
                let new_item = BoardView {
                    new_item: Some(form(priority, NewItemField::Title)),
                    ..board(priority)
                };
                let active = BoardView {
                    new_item: Some(form(priority, NewItemField::Priority)),
                    ..board(priority)
                };
                let choices = BoardView {
                    dropdown: form(priority, NewItemField::Priority).dropdown(),
                    ..board(priority)
                };
                let (label, value) = (format!("P{priority}"), format!("{priority} ▾"));
                for (place, view, text) in [
                    ("card", &board(priority), label.clone()),
                    ("panel", &panel, format!("{label}  ·  3pt")),
                    ("detail", &detail, format!("{label}  ·  3pt")),
                    ("preview", &preview, format!("{label} -")),
                    ("form", &new_item, value.clone()),
                    ("choices", &choices, format!("{priority}  ✓")),
                ] {
                    let color = color_of(view, &text);
                    let expected = priority_color(priority);
                    assert_eq!(color, expected, "{theme}: {label} in {place}");
                }
                // The active field has a background that needs another colour.
                assert_eq!(color_of(&active, &value), on_accent(), "{theme}");
            }
        });
    }

    /// A colour from elsewhere may be unreadable on a light or a dark background.
    #[test]
    fn only_the_theme_names_colours() {
        let directory = concat!(env!("CARGO_MANIFEST_DIR"), "/src/tui/ui");
        for entry in std::fs::read_dir(directory).expect("directory") {
            let path = entry.expect("entry").path();
            if path.ends_with("theme.rs") {
                continue;
            }
            let source = std::fs::read_to_string(&path).expect("source");
            for name in ["Color::", "Modifier::DIM"] {
                assert!(!source.contains(name), "{name} in {}", path.display());
            }
        }
    }
}
