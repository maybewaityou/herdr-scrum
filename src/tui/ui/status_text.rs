//! What the board says about its actions and reloads.

use std::collections::BTreeMap;
use std::fmt;
use std::ops::Deref;

use super::i18n::{fill, translate};
use crate::domain::Message;
use crate::service::LeftOpen;
use crate::tui::app::BoardView;

/// A status message, in the language of the TUI.
///
/// [`status_text!`] makes one from what the board itself has to say. It does not
/// compile unless `i18n.rs` has the Chinese, so that no message stays in English.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StatusText(String);

impl StatusText {
    /// Only for [`status_text!`], which checks the template.
    pub fn from_template(template: &'static str, values: &[&dyn fmt::Display]) -> Self {
        let values: Vec<String> = values.iter().map(ToString::to_string).collect();
        Self(fill(template, &values))
    }

    /// Text from elsewhere, as it is: what the service, the store or Git say, in the
    /// same words as in the CLI, or what [`explain`](super::explain) made of it.
    pub fn verbatim(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    /// A service message in the language of the board, with the aliases of the Machines.
    pub fn in_board(view: &BoardView, message: &Message) -> Self {
        Self(super::translate_in(view, message))
    }

    /// The same with only the aliases of the Machines at hand, such as in a worker that has no
    /// view.
    pub fn with_aliases(aliases: &BTreeMap<String, String>, message: &Message) -> Self {
        let view = BoardView {
            machine_aliases: aliases.clone(),
            ..BoardView::default()
        };
        Self(super::translate_in(&view, message))
    }

    /// Add something else that there is to say.
    pub fn push(&mut self, part: Self) {
        if !self.0.is_empty() {
            self.0.push_str(" · ");
        }
        self.0.push_str(&part.0);
    }

    /// Add in which Herdr session the tabs of released items stay open.
    pub fn push_left_open(&mut self, left_open: &LeftOpen) {
        for message in left_open.messages() {
            self.push(Self::from(&message));
        }
    }

    pub fn joined(parts: &[Self], separator: &str) -> Self {
        let texts: Vec<&str> = parts.iter().map(|part| part.0.as_str()).collect();
        Self(texts.join(separator))
    }
}

impl From<&Message> for StatusText {
    fn from(message: &Message) -> Self {
        Self(translate(message))
    }
}

impl Deref for StatusText {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for StatusText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl PartialEq<&str> for StatusText {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}

/// How many values a template takes.
pub const fn placeholders(template: &str) -> usize {
    let template = template.as_bytes();
    let (mut count, mut at) = (0, 1);
    while at < template.len() {
        if template[at - 1] == b'{' && template[at] == b'}' {
            count += 1;
        }
        at += 1;
    }
    count
}

/// A [`StatusText`] from an English template, whose `{}` stand for the values.
///
/// ```ignore
/// status_text!("{} is archived; restore it first", item.key)
/// ```
macro_rules! status_text {
    ($template:literal $(, $value:expr)* $(,)?) => {{
        // `cargo check` skips a `const` block, but not an item.
        const _: () = {
            assert!(
                $crate::tui::ui::is_translated($template),
                "add the Chinese for this status message to src/tui/ui/i18n.rs"
            );
            assert!(
                $crate::tui::ui::placeholders($template)
                    == <[&str]>::len(&[$(stringify!($value)),*]),
                "this status message needs one value for each {{}}"
            );
        };
        $crate::tui::ui::StatusText::from_template($template, &[$(&$value),*])
    }};
}
pub(crate) use status_text;

#[cfg(test)]
mod tests {
    use super::super::i18n::{in_chinese, is_translated};
    use super::*;

    #[test]
    fn the_board_speaks_the_language_of_the_tui_and_the_rest_stays_as_it_is() {
        let texts = || {
            let mut text = status_text!("{} moved (rank {})", "S-1", 3);
            text.push(StatusText::verbatim("disk full"));
            text.to_string()
        };
        assert_eq!(texts(), "S-1 moved (rank 3) · disk full");
        assert_eq!(in_chinese(texts), "已移动 S-1（排序值 3） · disk full");
    }

    #[test]
    fn a_text_without_a_translation_is_found_out() {
        assert!(is_translated("no item selected"));
        for text in ["no item selecteD", "no item", ""] {
            assert!(!is_translated(text), "{text}");
        }
    }

    #[test]
    fn placeholders_are_counted() {
        for (template, count) in [("", 0), ("{", 0), ("{}", 1), ("{} and {}{}", 3)] {
            assert_eq!(placeholders(template), count, "{template}");
        }
    }
}
