//! Texts that the TUI translates and the CLI prints in English.

use std::fmt;

use jiff::SignedDuration;
use serde::{Serialize, Serializer};

use super::facilitator::format_age;

/// What stands for a `{}` in a [`Message`]: text from elsewhere, which stays as it
/// is in every language, or a message of its own, which is translated with the
/// message around it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Text(String),
    Message(Message),
    /// Several messages one after the other, with the same text between them.
    Joined {
        separator: &'static str,
        messages: Vec<Message>,
    },
    /// English text of herdr-scrum whose words the TUI knows: what another Machine says, or a
    /// duration in the history. It is shown in the language of the board, and stays as it is if
    /// this version does not know it.
    Written(String),
    /// For how long something has been so. Each language has its own units.
    Lasted(SignedDuration),
}

impl Value {
    pub fn joined(messages: Vec<Message>, separator: &'static str) -> Self {
        Self::Joined {
            separator,
            messages,
        }
    }
}

impl From<String> for Value {
    fn from(text: String) -> Self {
        Self::Text(text)
    }
}

impl From<&str> for Value {
    fn from(text: &str) -> Self {
        Self::Text(text.to_string())
    }
}

impl From<SignedDuration> for Value {
    fn from(lasted: SignedDuration) -> Self {
        Self::Lasted(lasted)
    }
}

impl From<Message> for Value {
    fn from(message: Message) -> Self {
        Self::Message(message)
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Text(text) | Self::Written(text) => f.write_str(text),
            Self::Lasted(lasted) => f.write_str(&format_age(*lasted)),
            Self::Message(message) => message.fmt(f),
            Self::Joined {
                separator,
                messages,
            } => {
                for (index, message) in messages.iter().enumerate() {
                    if index > 0 {
                        f.write_str(separator)?;
                    }
                    message.fmt(f)?;
                }
                Ok(())
            }
        }
    }
}

/// A text that the TUI translates: each `{}` in the template stands for the next
/// value. Displaying or serializing it gives the English text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub template: &'static str,
    pub values: Vec<Value>,
}

impl Message {
    pub fn new<const N: usize>(template: &'static str, values: [String; N]) -> Self {
        let values = values.into_iter().map(Value::Text).collect();
        Self { template, values }
    }

    /// A message whose values may themselves be messages.
    pub fn parts(template: &'static str, values: Vec<Value>) -> Self {
        Self { template, values }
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
                match values.next() {
                    Some(value) => write!(f, "{value}")?,
                    None => f.write_str("")?,
                }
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
        let values: Vec<Value> = values
            .iter()
            .map(|value| Value::Text(value.to_string()))
            .collect();
        self.message(&Message::parts(template, values))
    }

    pub fn message(self, message: &Message) -> String {
        (self.0)(message)
    }
}
