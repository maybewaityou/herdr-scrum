//! A Reviewer's verdicts on single entries of a list: the acceptance criteria
//! of an item, or the Definition of Done.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A Reviewer's verdict on one entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntryVerdict {
    pub text: String,
    pub met: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Entry texts are matched case-insensitively and ignoring how they are spaced
/// or wrapped, so a reviewer echoing the brief does not need byte-exact copies.
pub fn same_text(left: &str, right: &str) -> bool {
    let words = |text: &str| -> Vec<String> {
        let words = text.split_whitespace();
        words.map(str::to_lowercase).collect()
    };
    words(left) == words(right)
}

/// Parse what a Reviewer passed with `flag` against the entries of `list`.
///
/// Accepts an array of objects. Each object names its entry by `text` (or
/// `item`) or by 1-based `index`, and gives `met` (aliases: `ok`, `pass`,
/// `passed`) plus an optional `note`. Returned verdicts use the text of the
/// entry so later lookups match exactly. When an entry gets several verdicts,
/// one that says it is unmet counts.
pub(super) fn parse_verdicts(
    flag: &str,
    list: &str,
    entries: &[&str],
    raw: &str,
) -> Result<Vec<EntryVerdict>, String> {
    let value: Value =
        serde_json::from_str(raw).map_err(|error| format!("{flag} is not valid JSON: {error}"))?;
    let reported = value
        .as_array()
        .ok_or_else(|| format!("{flag} must be a JSON array"))?;

    let mut verdicts: Vec<EntryVerdict> = Vec::new();
    for (position, object) in reported.iter().enumerate() {
        let position = position + 1;
        let object = object
            .as_object()
            .ok_or_else(|| format!("{flag} entry {position} must be an object"))?;
        let text = if let Some(index) = object.get("index").and_then(Value::as_u64) {
            let entry = usize::try_from(index)
                .ok()
                .and_then(|index| entries.get(index.checked_sub(1)?));
            *entry.ok_or_else(|| {
                format!("{flag} index {index} is out of range 1..={}", entries.len())
            })?
        } else {
            let text = object
                .get("text")
                .or_else(|| object.get("item"))
                .and_then(Value::as_str)
                .ok_or_else(|| format!("{flag} entry {position} needs \"text\" or \"index\""))?;
            *entries
                .iter()
                .find(|entry| same_text(entry, text))
                .ok_or_else(|| {
                    let known: Vec<_> = entries.iter().map(|entry| format!("{entry:?}")).collect();
                    format!(
                        "{flag} entry {text:?} is not in the {list}; expected one of: {}",
                        known.join(", ")
                    )
                })?
        };
        let met = ["met", "ok", "pass", "passed"]
            .iter()
            .find_map(|key| object.get(*key).and_then(Value::as_bool))
            .ok_or_else(|| format!("{flag} entry {text:?} needs a boolean \"met\""))?;
        let note = object
            .get("note")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|note| !note.is_empty())
            .map(str::to_string);
        let verdict = EntryVerdict {
            text: text.to_string(),
            met,
            note,
        };
        match verdicts
            .iter_mut()
            .find(|earlier| same_text(&earlier.text, text))
        {
            Some(earlier) if earlier.met || !met => *earlier = verdict,
            Some(_) => {}
            None => verdicts.push(verdict),
        }
    }
    Ok(verdicts)
}
