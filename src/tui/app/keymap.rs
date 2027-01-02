//! What the board adds to the shared key bindings: how texts name them, which input quits, and
//! which entries of `[keys]` have no effect.

use std::collections::BTreeMap;

use crossterm::event::KeyCode;

use crate::config::Config;
use crate::domain::keys::{KEY_NAMES, single_character};
use crate::domain::{Assignment, Message};
use crate::tui::ui::fill;

pub use crate::domain::keys::{KeyAction, Keymap};

impl Keymap {
    /// What in `[keys]` has no effect, and why, in the order of the names. The board and
    /// `doctor` warn of it; everything else in the file counts.
    pub fn ignored(config: &Config) -> Vec<Message> {
        let (keymap, refused) = Self::bind(&config.keys);
        let is_action = |name: &str| KEY_NAMES.iter().any(|(action, _)| *action == name);
        let names = config
            .keys
            .strings
            .keys()
            .chain(config.keys.not_strings.keys())
            .map(String::as_str);
        let unknown = names.filter(|name| !is_action(name));
        let unknown = unknown.map(|name| (name, config.unknown_key(name)));
        let refused = refused.into_iter().map(|name| {
            let value = &config.keys.strings[name];
            let entry = [name.to_string(), format!("{value:?}")];
            let holder = single_character(value).and_then(|key| keymap.action_for(key));
            let why = match holder {
                None => Message::new(
                    "`[keys] {} = {}` has no effect: a key is a single character",
                    entry,
                ),
                Some(holder) => {
                    let [name, value] = entry;
                    Message::new(
                        "`[keys] {} = {}` has no effect: this is the key of `{}`",
                        [name, value, Self::name(holder).to_string()],
                    )
                }
            };
            (name, why)
        });
        let wrong_type = config
            .keys
            .not_strings
            .iter()
            .filter(|(name, _)| is_action(name))
            .map(|(name, written)| {
                let why = Message::new(
                    "`[keys] {} = {}` has no effect: a key is a single character",
                    [name.clone(), written.clone()],
                );
                (name.as_str(), why)
            });
        let by_name: BTreeMap<&str, Message> = unknown.chain(refused).chain(wrong_type).collect();
        by_name.into_values().collect()
    }

    /// Whether `code` is the key of `[keys] quit`. Where the keyboard is not typing
    /// text, it does what Esc does.
    pub fn is_quit(&self, code: KeyCode) -> bool {
        matches!(code, KeyCode::Char(character) if self.quit_key() == Some(character))
    }

    /// The key of an action, as texts name it. Without one, they name the action as `[keys]`
    /// does, where it can get a key.
    pub fn label(&self, action: KeyAction) -> String {
        let key = self.key(action);
        key.unwrap_or_else(|| fill("`{}` (no key)", &[Self::name(action)]))
    }

    /// The keys that restore the selected item, which has to be marked for that.
    pub fn restore_keys(&self) -> String {
        let keys = [KeyAction::Mark, KeyAction::Archive].map(|action| self.label(action));
        keys.join(" · ")
    }

    /// How a sentence names a key: in backticks when the action has one, and as
    /// [`Self::label`] names the action when it has none.
    pub fn named(&self, action: KeyAction) -> String {
        match self.key(action) {
            Some(key) => format!("`{key}`"),
            None => self.label(action),
        }
    }

    /// The keys that a waiting sentence names: the one that answers the agent and the one
    /// that starts it again, as [`Self::named`] names them.
    pub fn waiting_keys(&self, assignment: Assignment) -> (String, String) {
        (
            self.named(KeyAction::Focus),
            self.named(KeyAction::for_assignment(assignment)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::collections::HashMap;

    use crossterm::event::{KeyCode, KeyModifiers};

    use crate::domain::keys::NO_KEY;
    use crate::tui::app::test_support::*;
    use crate::tui::ui::{in_chinese, translate};

    #[test]
    fn custom_keybindings_replace_defaults() {
        let mut app = test_app();
        app.view.keymap = bind(&[("new_item", "N")]);

        app.handle_key(KeyCode::Char('N'), KeyModifiers::NONE);
        assert!(app.view.new_item.is_some(), "the override opens the form");

        app.view.new_item = None;
        app.handle_key(KeyCode::Char('n'), KeyModifiers::NONE);
        assert!(
            app.view.new_item.is_none(),
            "the old default no longer opens the form"
        );
    }

    fn keys(keys: &[(&str, &str)]) -> crate::config::KeysConfig {
        let keys = keys
            .iter()
            .map(|(name, key)| (name.to_string(), key.to_string()));
        HashMap::from_iter(keys).into()
    }

    fn bind(bound: &[(&str, &str)]) -> Keymap {
        Keymap::from_config(&keys(bound))
    }

    #[test]
    fn the_key_of_an_action_that_moves_is_free_for_another_one() {
        let all_count = |bound: &[(&str, &str)]| {
            let keymap = bind(bound);
            for (name, key) in bound {
                let character = key.chars().next().expect("a key");
                let has_it = keymap.action_for(character).map(Keymap::name);
                assert_eq!(has_it, Some(*name), "{key} in {bound:?}");
            }
            let config = Config {
                keys: keys(bound),
                ..Config::default()
            };
            assert!(Keymap::ignored(&config).is_empty(), "{bound:?}");
        };
        let default = Keymap::default();
        let bindings = KEY_NAMES.iter();
        let bindings = bindings.map(|(name, action)| (*name, default.get(*action).to_string()));
        let bindings: Vec<_> = bindings.collect();
        for (index, (name, key)) in bindings.iter().enumerate() {
            for (other, theirs) in bindings.iter().filter(|(other, _)| other != name) {
                all_count(&[(name, theirs), (other, "x")]);
                all_count(&[(name, theirs), (other, key)]);
            }
            // Three in a circle, in both directions.
            let after = |steps| &bindings[(index + steps) % bindings.len()];
            let ((second, two), (third, three)) = (after(1), after(2));
            all_count(&[(name, two), (second, three), (third, key)]);
            all_count(&[(name, three), (second, key), (third, two)]);
        }
    }

    #[test]
    fn what_has_no_effect_is_named_with_the_reason() {
        let ignored = |bound: &[(&str, &str)]| {
            let config = Config {
                keys: keys(bound),
                misplaced_keys: ["workspace_mode", "start"].map(String::from).into(),
                ..Config::default()
            };
            let said = Keymap::ignored(&config);
            let chinese = in_chinese(|| said.iter().map(translate).collect::<Vec<_>>());
            (said.iter().map(Message::to_string).collect(), chinese)
        };
        for (bound, english, chinese) in [
            (
                &[("strat", "x")][..],
                "`[keys]` has no setting `strat`",
                "`[keys]` 里没有 `strat` 这个设置",
            ),
            (
                &[("workspace_mode", "worktree")],
                "`[keys]` has no setting `workspace_mode`; move it above the first `[...]`",
                "`[keys]` 里没有 `workspace_mode` 这个设置，请把它移到第一个 `[...]` 之前",
            ),
            // This is an action, although there is a section with the name.
            (
                &[("start", "ctrl-s")],
                "`[keys] start = \"ctrl-s\"` has no effect: a key is a single character",
                "`[keys] start = \"ctrl-s\"` 不生效：按键只能是一个字符",
            ),
            (
                &[("start", "")],
                "`[keys] start = \"\"` has no effect: a key is a single character",
                "`[keys] start = \"\"` 不生效：按键只能是一个字符",
            ),
            (
                &[("start", " ")],
                "`[keys] start = \" \"` has no effect: this is the key of `mark`",
                "`[keys] start = \" \"` 不生效：这是 `mark` 的按键",
            ),
            (
                &[("start", "w"), ("rework", "w")],
                "`[keys] start = \"w\"` has no effect: this is the key of `rework`",
                "`[keys] start = \"w\"` 不生效：这是 `rework` 的按键",
            ),
            (
                &[("start", "w"), ("done", "w")],
                "`[keys] done = \"w\"` has no effect: this is the key of `start`",
                "`[keys] done = \"w\"` 不生效：这是 `start` 的按键",
            ),
            (
                &[("new_item", "e"), ("edit", "x"), ("start", "e")],
                "`[keys] new_item = \"e\"` has no effect: this is the key of `start`",
                "`[keys] new_item = \"e\"` 不生效：这是 `start` 的按键",
            ),
        ] {
            let said: (Vec<String>, Vec<String>) = ignored(bound);
            assert_eq!(said, (vec![english.into()], vec![chinese.into()]));
        }

        for right in [
            &[][..],
            &[("start", "x"), ("edit", "e"), ("rework", "w")],
            &[("start", "w")],
            &[("start", "w"), ("rework", "x")],
        ] {
            assert_eq!(ignored(right), (vec![], vec![]), "{right:?}");
        }
        // `start` cannot move, so it still has the key that `done` wants.
        let (said, _) = ignored(&[("done", "s"), ("start", "x"), ("rework", "x")]);
        assert_eq!(
            said,
            [
                "`[keys] done = \"s\"` has no effect: this is the key of `start`",
                "`[keys] start = \"x\"` has no effect: this is the key of `rework`",
            ]
        );
        // All of them, in the order of the names.
        let (said, _) = ignored(&[
            ("strat", "x"),
            ("start", "xx"),
            ("done", "m"),
            ("edit", "Z"),
        ]);
        let named: Vec<_> = said
            .iter()
            .map(|it: &String| it.split('`').nth(1))
            .collect();
        assert_eq!(
            named,
            [
                Some("[keys] done = \"m\""),
                Some("[keys] start = \"xx\""),
                Some("[keys]")
            ]
        );
    }

    #[test]
    fn a_text_names_an_action_that_has_no_key() {
        let keymap = bind(&[("start", "w"), ("done", "\t")]);
        let labels =
            || [KeyAction::Rework, KeyAction::Done, KeyAction::Start].map(|it| keymap.label(it));
        assert_eq!(labels(), ["`rework` (no key)", "`done` (no key)", "w"]);
        assert_eq!(
            in_chinese(labels),
            ["`rework`（未绑定）", "`done`（未绑定）", "w"]
        );
        // What an action without a key has is no key.
        assert_eq!(keymap.action_for(NO_KEY), None);
    }
}
