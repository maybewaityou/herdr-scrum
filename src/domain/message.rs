//! Texts that the TUI translates and the CLI prints in English.

use std::fmt;

/// A text that the TUI translates: each `{}` in the template stands for the next
/// value. Displaying it gives the English text.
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
