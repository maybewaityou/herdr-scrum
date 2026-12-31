//! How far a Developer Agent says that it has come with an item.

use std::fmt;
use std::str::FromStr;

use serde::Serialize;
use serde_json::Value;

use super::item::DomainError;

/// The parts into which a Developer Agent has divided its work on an item, and how many of them
/// are done. Only the agent knows what they are: nobody checks them, and they are neither the
/// points nor the acceptance criteria of the item.
///
/// There are 1 to [`Steps::MOST`], and no more are done than there are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Steps {
    pub done: u32,
    pub total: u32,
}

impl Steps {
    pub const MOST: u32 = 99;

    pub fn new(done: u32, total: u32) -> Result<Self, DomainError> {
        if !(1..=Self::MOST).contains(&total) {
            return Err(DomainError::WrongNumberOfSteps(total));
        }
        if done > total {
            return Err(DomainError::MoreStepsDoneThanThereAre { done, total });
        }
        Ok(Self { done, total })
    }

    /// Read what [`Serialize`] writes; `None` if it is anything else.
    pub fn read(value: &Value) -> Option<Self> {
        let number = |name: &str| value[name].as_u64()?.try_into().ok();
        Self::new(number("done")?, number("total")?).ok()
    }
}

impl fmt::Display for Steps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.done, self.total)
    }
}

impl FromStr for Steps {
    type Err = DomainError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let numbers = value.split_once('/').and_then(|(done, total)| {
            let number = |text: &str| text.trim().parse::<u32>().ok();
            Some((number(done)?, number(total)?))
        });
        let (done, total) = numbers.ok_or(DomainError::NotSteps)?;
        Self::new(done, total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_are_read_as_they_are_written() {
        for (text, done, total) in [("2/5", 2, 5), ("0/1", 0, 1), (" 99 / 99 ", 99, 99)] {
            let steps: Steps = text.parse().expect(text);
            assert_eq!((steps.done, steps.total), (done, total));
            assert_eq!(steps.to_string(), format!("{done}/{total}"));
        }
        let json = serde_json::to_value(Steps { done: 2, total: 5 }).expect("json");
        assert_eq!(json, serde_json::json!({ "done": 2, "total": 5 }));
        assert_eq!(Steps::read(&json), Some(Steps { done: 2, total: 5 }));
    }

    #[test]
    fn what_cannot_be_is_refused_with_the_reason() {
        let not_steps = "the steps must be two numbers like 2/5: how many are done, and how many \
                         there are";
        for (text, reason) in [
            ("6/5", "6 steps cannot be done if there are only 5"),
            ("0/0", "there must be 1 to 99 steps, not 0"),
            ("1/100", "there must be 1 to 99 steps, not 100"),
            ("abc", not_steps),
            ("", not_steps),
            ("3", not_steps),
            ("-1/5", not_steps),
            ("1/2/3", not_steps),
            ("1/99999999999", not_steps),
        ] {
            let error = text.parse::<Steps>().expect_err(text);
            assert_eq!(error.to_string(), reason, "{text}");
        }
    }
}
