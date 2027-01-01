//! The marks of a card. They are only defined here, so that the help explains what the cards
//! show.

use ratatui::style::{Color, Style};
use ratatui::text::Span;

use super::i18n::tr;
use super::theme::{accent, gray, green, machine_colors, red, yellow};
use crate::domain::Difficulty;

/// A mark of a card. The symbol is one cell wide in every font, unlike an emoji or a logo.
#[derive(Clone, Copy)]
pub(super) struct Mark {
    /// With the blank between it and a text behind it.
    pub symbol: &'static str,
    /// A function because it depends on the theme.
    color: fn() -> Color,
    /// What the help says about it, which has to be understood without the colour.
    pub meaning: &'static str,
}

/// The human has marked the item for an action on several.
pub(super) const MARKED: Mark = Mark::new("✓ ", green, "marked");
/// The item waits for others that are not finished.
pub(super) const WAITS: Mark = Mark::new("⛓ ", yellow, "waits for other items");
pub(super) const GOAL: Mark = Mark::new("◎ ", accent, "serves the Sprint Goal");
/// Stands before the name of a Machine. On a card it has the colour of that one.
pub(super) const MACHINE: Mark = Mark::new("▣ ", || machine_colors()[0], "machine");
pub(super) const NEEDS_YOU: Mark = Mark::new("⚠ ", yellow, "needs you");
/// The item was returned for Rework and is being worked on again.
pub(super) const REWORK: Mark = Mark::new("↩ ", red, "returned for Rework");

/// The kinds of agents that have a mark of their own. On a card it has the colour of what the
/// agent is doing, and this one if nobody knows that.
const AGENTS: [Mark; 6] = [
    Mark::new("✳ ", gray, "claude"),
    Mark::new("⬡ ", gray, "codex"),
    Mark::new("π ", gray, "pi"),
    Mark::new("Ω ", gray, "omp"),
    Mark::new("✦ ", gray, "gemini"),
    Mark::new("✦ ", gray, "agy"),
];
const OTHER_AGENT: Mark = Mark::new("◇ ", gray, "other agents");

impl Mark {
    const fn new(symbol: &'static str, color: fn() -> Color, meaning: &'static str) -> Self {
        Self {
            symbol,
            color,
            meaning,
        }
    }

    /// Behind something else, as in the first line of a card, which has the `style`.
    pub fn behind(self, style: Style) -> Span<'static> {
        let text = format!(" {}", self.symbol.trim_end());
        Span::styled(text, style.fg((self.color)()))
    }

    /// Without a blank, for a place of one cell in a line that has the `style`.
    pub fn alone(self, style: Style) -> Span<'static> {
        Span::styled(self.symbol.trim_end(), style.fg((self.color)()))
    }

    /// Such as `▲ hard`, for where there is room to say what the mark means.
    pub fn label(self) -> String {
        format!("{}{}", self.symbol, tr(self.meaning))
    }

    /// The same for the help, with the symbol in its colour.
    pub fn explained(self) -> [Span<'static>; 2] {
        let symbol = Span::styled(self.symbol, Style::default().fg((self.color)()));
        [symbol, Span::raw(tr(self.meaning))]
    }
}

/// Nobody has to say how hard an item is, and one of which nobody has said it has no mark.
pub(super) fn difficulty_mark(difficulty: Difficulty) -> Mark {
    let symbol = match difficulty {
        Difficulty::Easy => "▽ ",
        Difficulty::Medium => "◐ ",
        Difficulty::Hard => "▲ ",
    };
    Mark::new(symbol, gray, difficulty.as_str())
}

pub fn difficulty_label(difficulty: Difficulty) -> String {
    difficulty_mark(difficulty).label()
}

/// What stands before the name of an agent of this `kind`.
pub(super) fn agent_mark(kind: &str) -> &'static str {
    let mark = AGENTS.iter().find(|mark| mark.meaning == kind);
    mark.unwrap_or(&OTHER_AGENT).symbol
}

/// All marks of a card, in the lines of the help.
pub(super) fn all_marks() -> [Vec<Mark>; 3] {
    let difficulties = Difficulty::ALL.map(difficulty_mark).into_iter();
    [
        vec![MARKED, WAITS, GOAL],
        difficulties.chain([MACHINE, NEEDS_YOU, REWORK]).collect(),
        AGENTS.into_iter().chain([OTHER_AGENT]).collect(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the code of the cards has besides marks: punctuation, the bar, the selected card,
    /// the lower border of a column and the Product Goal in the header. `●` stands before what
    /// an agent is doing if nobody knows its kind, and the word behind it says all there is.
    const NO_MARKS: &str = "·…→━─▸↑↓◆●×";

    #[test]
    fn the_help_explains_every_mark_in_the_code_of_the_cards() {
        let explained = all_marks().concat();
        let explained: String = explained.iter().map(|mark| mark.symbol).collect();
        for (file, source) in [
            ("board.rs", include_str!("board.rs")),
            ("machines.rs", include_str!("machines.rs")),
            ("marks.rs", include_str!("marks.rs")),
        ] {
            let (code, _) = source.split_once("#[cfg(test)]").expect("tests");
            let lines = code.lines();
            let lines = lines.filter(|line| !line.trim_start().starts_with("//"));
            for symbol in lines.flat_map(str::chars).filter(|it| !it.is_ascii()) {
                assert!(
                    explained.contains(symbol) || NO_MARKS.contains(symbol),
                    "{symbol} in {file}: define it in marks.rs and add it to `all_marks`"
                );
            }
        }
    }

    #[test]
    fn a_mark_takes_one_cell_and_stands_for_one_thing() {
        let marks = all_marks().concat();
        for (at, mark) in marks.iter().enumerate() {
            let symbol = mark.symbol;
            assert_eq!(Span::raw(symbol).width(), 2, "{symbol}: with the blank");
            assert_eq!(symbol.chars().count(), 2, "{symbol}");
            assert_eq!(Span::raw(symbol.trim_end()).width(), 1, "{symbol}");
            assert!(!NO_MARKS.contains(symbol.trim_end()), "{symbol}");
            let same = marks[..at].iter().filter(|other| other.symbol == symbol);
            let same: Vec<&str> = same.map(|other| other.meaning).collect();
            // Both are by Google.
            let expected: &[&str] = match mark.meaning {
                "agy" => &["gemini"],
                _ => &[],
            };
            assert_eq!(same, expected, "{symbol}");
        }
    }

    #[test]
    fn a_kind_of_agent_without_a_mark_of_its_own_has_the_common_one() {
        assert_eq!(agent_mark("claude"), "✳ ");
        assert_eq!(agent_mark("agy"), agent_mark("gemini"));
        assert_eq!(agent_mark("cursor"), "◇ ");
    }
}
