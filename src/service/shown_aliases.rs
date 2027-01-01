//! What the human calls the Machines, for the copies of the boards that this computer shares. The
//! aliases are in its settings, and another Machine has nothing but the copy. So whoever makes the
//! next one has it say what they are, and the board there goes by that instead of its own settings.

use std::collections::BTreeMap;

use crate::config::Config;
use crate::domain::valid_aliases;
use crate::store::{Store, StoreError};

/// Have the next copies say what the settings say now. They are read anew for every step, so a
/// change gets there with the next copy.
pub(super) fn show(store: &mut Store, config: &Config) -> Result<(), StoreError> {
    store.show_machine_aliases(&config.machine_aliases())
}

/// The aliases of the Machines on the board of another one, from its copy. One that the settings
/// here would not take counts as none: it is a text from elsewhere.
pub fn aliases_in_copy(copy: &Store) -> Result<BTreeMap<String, String>, StoreError> {
    Ok(valid_aliases(&copy.shown_machine_aliases()?))
}

/// What the Machines are called on the board that `store` holds: this computer's settings for its
/// own board, and what the copy says for the board of another Machine.
pub fn aliases_for_board(
    store: &Store,
    config: &Config,
) -> Result<BTreeMap<String, String>, StoreError> {
    if store.is_copy() {
        aliases_in_copy(store)
    } else {
        Ok(config.machine_aliases())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_is_held_to_the_rules_of_the_settings() {
        let mut copy = Store::open_in_memory().expect("open");
        assert_eq!(aliases_in_copy(&copy).expect("read"), BTreeMap::new());
        let too_wide = "x".repeat(21);
        let said = [
            ("air", "M6 主机"),
            ("mini", "M6 主机"),
            ("old", "a\u{1b}[2J"),
            ("pro", " M4 "),
            ("vps", &too_wide),
        ];
        let said = said.map(|(name, alias)| (name.to_string(), alias.to_string()));
        copy.show_machine_aliases(&said.into()).expect("show");
        let shown = aliases_in_copy(&copy).expect("read");
        let shown: Vec<(&str, &str)> = shown.iter().map(|(a, b)| (&**a, &**b)).collect();
        assert_eq!(shown, [("air", "M6 主机"), ("pro", "M4")]);
    }
}
