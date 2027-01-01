//! The colours that the human can choose for a Machine on the board.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

/// A colour for a Machine as the human has chosen it. What the board shows for a name is up to
/// its theme, so that it can be read on a dark and on a light background.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MachineColor {
    Named(ColorName),
    /// Red, green and blue, for `#rrggbb`.
    Rgb(u8, u8, u8),
}

/// The colours that have a name. The board gives the first six to Machines by itself, the others
/// only if the human chooses them. None is called red, yellow or green, which stand for the state of
/// an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorName {
    Cyan,
    Sky,
    Blue,
    Violet,
    Lavender,
    Pink,
    Teal,
    Mint,
    Indigo,
    Purple,
    Magenta,
    Rose,
    Coral,
    Orange,
    Brown,
    Silver,
}

impl ColorName {
    /// In the order in which the themes have them.
    pub const ALL: [Self; 16] = [
        Self::Cyan,
        Self::Sky,
        Self::Blue,
        Self::Violet,
        Self::Lavender,
        Self::Pink,
        Self::Teal,
        Self::Mint,
        Self::Indigo,
        Self::Purple,
        Self::Magenta,
        Self::Rose,
        Self::Coral,
        Self::Orange,
        Self::Brown,
        Self::Silver,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cyan => "cyan",
            Self::Sky => "sky",
            Self::Blue => "blue",
            Self::Violet => "violet",
            Self::Lavender => "lavender",
            Self::Pink => "pink",
            Self::Teal => "teal",
            Self::Mint => "mint",
            Self::Indigo => "indigo",
            Self::Purple => "purple",
            Self::Magenta => "magenta",
            Self::Rose => "rose",
            Self::Coral => "coral",
            Self::Orange => "orange",
            Self::Brown => "brown",
            Self::Silver => "silver",
        }
    }
}

/// Somebody has written something else than a colour for a Machine.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "color must be one of {names}, or like \"#a98bfb\", not {0:?}",
    names = ColorName::ALL.map(ColorName::as_str).join(", ")
)]
pub struct NoMachineColor(pub String);

impl FromStr for MachineColor {
    type Err = NoMachineColor;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let color = text.trim().to_ascii_lowercase();
        let named = ColorName::ALL.into_iter().find(|it| it.as_str() == color);
        let chosen = named.map(Self::Named).or_else(|| rgb(&color));
        chosen.ok_or_else(|| NoMachineColor(text.to_string()))
    }
}

fn rgb(text: &str) -> Option<MachineColor> {
    let digits = text.strip_prefix('#')?;
    // The number may have a sign in front of it for the standard library.
    if digits.len() != 6 || !digits.bytes().all(|digit| digit.is_ascii_hexdigit()) {
        return None;
    }
    let [_, red, green, blue] = u32::from_str_radix(digits, 16).ok()?.to_be_bytes();
    Some(MachineColor::Rgb(red, green, blue))
}

/// As the settings and the copies of a board have it, in lowercase.
impl fmt::Display for MachineColor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Named(name) => f.write_str(name.as_str()),
            Self::Rgb(red, green, blue) => write!(f, "#{red:02x}{green:02x}{blue:02x}"),
        }
    }
}

/// Those of these colours, by the names of their Machines, that the settings would take as well.
/// They come from another computer.
pub fn valid_machine_colors(colors: &BTreeMap<String, String>) -> BTreeMap<String, MachineColor> {
    let valid = colors
        .iter()
        .filter_map(|(name, color)| Some((name.clone(), color.parse().ok()?)));
    valid.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_color_is_a_name_or_a_number_in_any_case() {
        for (text, expected, written) in [
            ("cyan", MachineColor::Named(ColorName::Cyan), "cyan"),
            ("SKY", MachineColor::Named(ColorName::Sky), "sky"),
            ("blue", MachineColor::Named(ColorName::Blue), "blue"),
            (" Violet ", MachineColor::Named(ColorName::Violet), "violet"),
            (
                "lavender",
                MachineColor::Named(ColorName::Lavender),
                "lavender",
            ),
            ("pink", MachineColor::Named(ColorName::Pink), "pink"),
            ("Teal", MachineColor::Named(ColorName::Teal), "teal"),
            ("silver", MachineColor::Named(ColorName::Silver), "silver"),
            ("#a98bfb", MachineColor::Rgb(0xa9, 0x8b, 0xfb), "#a98bfb"),
            ("#00FF0a", MachineColor::Rgb(0, 0xff, 0x0a), "#00ff0a"),
        ] {
            let color: MachineColor = text.parse().expect(text);
            assert_eq!(color, expected, "{text}");
            assert_eq!(color.to_string(), written);
            assert_eq!(written.parse(), Ok(expected));
        }
    }

    #[test]
    fn every_name_is_a_color() {
        for (index, name) in ColorName::ALL.into_iter().enumerate() {
            let text = name.as_str();
            assert_eq!(text.parse(), Ok(MachineColor::Named(name)));
            assert_eq!(
                name as usize, index,
                "the themes have {text} in another place"
            );
        }
    }

    #[test]
    fn anything_else_is_refused_with_what_it_can_be() {
        for text in [
            "",
            "red",
            "yellow",
            "green",
            "a98bfb",
            "#fff",
            "#a98bfbff",
            "#a98bfg",
            "#+98bfb",
            "#紫色",
            "violet\u{1b}[2J",
        ] {
            assert!(text.parse::<MachineColor>().is_err(), "{text:?}");
        }
        let error = "Red".parse::<MachineColor>().expect_err("a state");
        assert_eq!(
            error.to_string(),
            "color must be one of cyan, sky, blue, violet, lavender, pink, teal, mint, indigo, \
             purple, magenta, rose, coral, orange, brown, silver, or like \"#a98bfb\", not \"Red\""
        );
    }
}
