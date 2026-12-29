//! Texts that the TUI translates and the CLI prints in English.

use std::fmt;

use serde::{Serialize, Serializer};

/// A text that the TUI translates: each `{}` in the template stands for the next
/// value. Displaying or serializing it gives the English text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub template: &'static str,
    pub values: Vec<String>,
}

impl Message {
    pub fn new<const N: usize>(template: &'static str, values: [String; N]) -> Self {
        Self {
            template,
            values: values.into(),
        }
    }

    /// A text from elsewhere, which stays as it is in every language.
    pub fn verbatim(text: impl Into<String>) -> Self {
        Self::new("{}", [text.into()])
    }

    /// Several of them in English.
    pub fn join(messages: &[Self], separator: &str) -> String {
        let texts: Vec<String> = messages.iter().map(Self::to_string).collect();
        texts.join(separator)
    }
}

impl fmt::Display for Message {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut values = self.values.iter();
        for (index, text) in self.template.split("{}").enumerate() {
            if index > 0 {
                f.write_str(values.next().map_or("", String::as_str))?;
            }
            f.write_str(text)?;
        }
        Ok(())
    }
}

impl Serialize for Message {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

/// The language of a report. Documents and the CLI are in English; the TUI shows the
/// same reports in its own language.
#[derive(Debug, Clone, Copy)]
pub struct Wording(fn(&Message) -> String);

impl Wording {
    pub const ENGLISH: Self = Self(Message::to_string);

    pub const fn new(translate: fn(&Message) -> String) -> Self {
        Self(translate)
    }

    /// Fill the `{}` in the template with the values, which are in this language already.
    pub fn say(self, template: &'static str, values: &[&dyn fmt::Display]) -> String {
        self.message(&Message {
            template,
            values: values.iter().map(ToString::to_string).collect(),
        })
    }

    pub fn message(self, message: &Message) -> String {
        (self.0)(message)
    }
}
