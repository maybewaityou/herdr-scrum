//! The colours that the human has chosen for the Machines, for the copies of the boards that this
//! computer shares. They get there as the aliases do, and the board of another Machine goes by them
//! instead of its own settings.

use std::collections::BTreeMap;

use crate::config::Config;
use crate::domain::{MachineColor, valid_machine_colors};
use crate::store::{Store, StoreError};

/// Have the next copies say what the settings say now.
pub(super) fn show(store: &mut Store, config: &Config) -> Result<(), StoreError> {
    store.show_machine_colors(&config.machine_colors())
}

/// The colours chosen for the Machines on the board of another one, from its copy. One that the
/// settings here would not take counts as none: it is a text from elsewhere.
pub fn colors_in_copy(copy: &Store) -> Result<BTreeMap<String, MachineColor>, StoreError> {
    Ok(valid_machine_colors(&copy.shown_machine_colors()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::machine_color::ColorName;

    #[test]
    fn a_copy_is_held_to_the_rules_of_the_settings() {
        let mut copy = Store::open_in_memory().expect("open");
        assert_eq!(colors_in_copy(&copy).expect("read"), BTreeMap::new());
        let said = [
            ("air", "Violet"),
            ("mini", "red"),
            ("old", "pink\u{1b}[2J"),
            ("pro", "#A98BFB"),
            ("vps", "#a98bf"),
        ];
        let said = said.map(|(name, color)| (name.to_string(), color.to_string()));
        copy.show_machine_colors(&said.into()).expect("show");
        let shown = colors_in_copy(&copy).expect("read");
        let expected = [
            ("air", MachineColor::Named(ColorName::Violet)),
            ("pro", MachineColor::Rgb(0xa9, 0x8b, 0xfb)),
        ];
        let expected = expected.map(|(name, color)| (name.to_string(), color));
        assert_eq!(shown, expected.into());
    }
}
