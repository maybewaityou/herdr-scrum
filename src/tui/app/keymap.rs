//! Configurable single-key bindings for board actions.

use std::collections::{BTreeMap, HashMap};

use crate::config::Config;
use crate::domain::Message;
use crate::tui::ui::fill;

/// Configurable single-character board actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAction {
    NewItem,
    Edit,
    Move,
    Start,
    Review,
    Diff,
    Rework,
    Prompt,
    Done,
    Block,
    Unblock,
    Rename,
    Link,
    Unlink,
    Focus,
    Plan,
    Archive,
    RankUp,
    RankDown,
    Mark,
    Filter,
    ClearFilter,
    Reload,
    Help,
    Quit,
    SprintStart,
    SprintEdit,
    SprintClose,
    SprintHistory,
    Standup,
    Planner,
    ToggleCancelled,
    ToggleArchived,
    ToggleDetails,
    Burndown,
    Cfd,
    Swimlane,
    SprintReview,
    Retro,
    YourTurn,
    Boards,
    Depend,
    FollowUps,
    Assign,
    EditConfig,
}

impl KeyAction {
    /// Whether the board of another Machine has this too: it changes nothing but what is on
    /// the screen here, or the settings of this computer.
    pub fn only_shows(self) -> bool {
        match self {
            Self::Mark
            | Self::Filter
            | Self::ClearFilter
            | Self::YourTurn
            | Self::Reload
            | Self::Help
            | Self::Quit
            | Self::SprintHistory
            | Self::Boards
            | Self::Standup
            | Self::ToggleCancelled
            | Self::ToggleArchived
            | Self::ToggleDetails
            | Self::Burndown
            | Self::Cfd
            | Self::Swimlane
            | Self::SprintReview
            | Self::Retro
            | Self::FollowUps
            | Self::EditConfig => true,
            Self::NewItem
            | Self::Edit
            | Self::Move
            | Self::Start
            | Self::Review
            | Self::Diff
            | Self::Rework
            | Self::Prompt
            | Self::Done
            | Self::Block
            | Self::Unblock
            | Self::Rename
            | Self::Link
            | Self::Unlink
            | Self::Focus
            | Self::Plan
            | Self::Depend
            | Self::Assign
            | Self::Archive
            | Self::RankUp
            | Self::RankDown
            | Self::SprintStart
            | Self::SprintEdit
            | Self::SprintClose
            | Self::Planner => false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Keymap {
    new_item: char,
    edit: char,
    move_item: char,
    start: char,
    review: char,
    diff: char,
    rework: char,
    prompt: char,
    done: char,
    block: char,
    unblock: char,
    rename: char,
    link: char,
    unlink: char,
    focus: char,
    plan: char,
    archive: char,
    rank_up: char,
    rank_down: char,
    mark: char,
    filter: char,
    clear_filter: char,
    reload: char,
    help: char,
    quit: char,
    sprint_start: char,
    sprint_edit: char,
    sprint_close: char,
    sprint_history: char,
    standup: char,
    planner: char,
    toggle_cancelled: char,
    toggle_archived: char,
    toggle_details: char,
    burndown: char,
    cfd: char,
    swimlane: char,
    sprint_review: char,
    retro: char,
    your_turn: char,
    boards: char,
    depend: char,
    follow_ups: char,
    assign: char,
    edit_config: char,
}

/// No key sends this, so an action that is bound to it has none.
const NO_KEY: char = '\0';

impl Default for Keymap {
    fn default() -> Self {
        Self {
            new_item: 'n',
            edit: 'e',
            move_item: 'm',
            start: 's',
            review: 'v',
            diff: 'D',
            rework: 'w',
            prompt: 'p',
            done: 'd',
            block: 'b',
            unblock: 'u',
            rename: 'R',
            link: 'L',
            unlink: 'U',
            focus: 'f',
            plan: 'P',
            archive: 'A',
            rank_up: '[',
            rank_down: ']',
            mark: ' ',
            filter: '/',
            clear_filter: 'c',
            reload: 'r',
            help: '?',
            quit: 'q',
            sprint_start: 'S',
            sprint_edit: 'E',
            sprint_close: 'X',
            sprint_history: 'V',
            standup: 't',
            planner: 'G',
            toggle_cancelled: 'C',
            toggle_archived: 'H',
            toggle_details: 'i',
            burndown: 'B',
            cfd: 'F',
            swimlane: 'W',
            sprint_review: 'I',
            retro: 'T',
            your_turn: 'y',
            boards: 'o',
            depend: 'a',
            follow_ups: 'O',
            assign: 'M',
            edit_config: ',',
        }
    }
}

/// The actions that came after version 0.3.0, whose users may have bound something else to these
/// keys; see [`Keymap::give_way`]. Every new action belongs here.
const LATER_ACTIONS: &[KeyAction] = &[
    KeyAction::EditConfig,
    KeyAction::Assign,
    KeyAction::Boards,
    KeyAction::FollowUps,
    KeyAction::Depend,
    KeyAction::YourTurn,
    KeyAction::ToggleDetails,
    KeyAction::Rework,
    KeyAction::Retro,
    KeyAction::Diff,
];

/// Overrides are applied in this order. If two actions are bound to the same key, the first
/// one gets it, so a change of the order changes the keys of users.
const KEY_NAMES: &[(&str, KeyAction)] = &[
    ("edit_config", KeyAction::EditConfig),
    ("assign", KeyAction::Assign),
    ("boards", KeyAction::Boards),
    ("follow_ups", KeyAction::FollowUps),
    ("depend", KeyAction::Depend),
    ("your_turn", KeyAction::YourTurn),
    ("toggle_details", KeyAction::ToggleDetails),
    ("rework", KeyAction::Rework),
    ("retro", KeyAction::Retro),
    ("new_item", KeyAction::NewItem),
    ("edit", KeyAction::Edit),
    ("move", KeyAction::Move),
    ("start", KeyAction::Start),
    ("review", KeyAction::Review),
    ("diff", KeyAction::Diff),
    ("prompt", KeyAction::Prompt),
    ("done", KeyAction::Done),
    ("block", KeyAction::Block),
    ("unblock", KeyAction::Unblock),
    ("rename", KeyAction::Rename),
    ("link", KeyAction::Link),
    ("unlink", KeyAction::Unlink),
    ("focus", KeyAction::Focus),
    ("plan", KeyAction::Plan),
    ("archive", KeyAction::Archive),
    ("rank_up", KeyAction::RankUp),
    ("rank_down", KeyAction::RankDown),
    ("mark", KeyAction::Mark),
    ("filter", KeyAction::Filter),
    ("clear_filter", KeyAction::ClearFilter),
    ("reload", KeyAction::Reload),
    ("help", KeyAction::Help),
    ("quit", KeyAction::Quit),
    ("sprint_start", KeyAction::SprintStart),
    ("sprint_edit", KeyAction::SprintEdit),
    ("sprint_close", KeyAction::SprintClose),
    ("sprint_history", KeyAction::SprintHistory),
    ("standup", KeyAction::Standup),
    ("planner", KeyAction::Planner),
    ("toggle_cancelled", KeyAction::ToggleCancelled),
    ("toggle_archived", KeyAction::ToggleArchived),
    ("burndown", KeyAction::Burndown),
    ("cfd", KeyAction::Cfd),
    ("swimlane", KeyAction::Swimlane),
    ("sprint_review", KeyAction::SprintReview),
];

/// An entry of `[keys]` that has no effect.
struct Refused {
    name: &'static str,
    /// The action that had the key when this one was to get it. `None` if the value is not a
    /// single character.
    holder: Option<KeyAction>,
}

impl Keymap {
    /// Apply valid single-character overrides from `[keys]`. A character
    /// already used by another action is ignored, so defaults stay reachable.
    /// [`Self::ignored`] says what that was.
    pub fn from_config(keys: &HashMap<String, String>) -> Self {
        Self::bind(keys).0
    }

    fn bind(keys: &HashMap<String, String>) -> (Self, Vec<Refused>) {
        let mut keymap = Self::default();
        keymap.give_way(keys);
        let mut refused = Vec::new();
        for (name, action) in KEY_NAMES {
            let Some(value) = keys.get(*name) else {
                continue;
            };
            let mut chars = value.chars();
            let (Some(character), None) = (chars.next(), chars.next()) else {
                refused.push(Refused { name, holder: None });
                continue;
            };
            let holder = keymap.action_for(character);
            if holder.is_none_or(|current| current == *action) {
                keymap.set(*action, character);
            } else {
                refused.push(Refused { name, holder });
            }
        }
        (keymap, refused)
    }

    /// Leave the default key of an action that came later to the one that the user has bound
    /// to it, so that an update does not take a key away from them. The later action keeps it
    /// if they have chosen it for that one too. Otherwise it has none until they give it one.
    fn give_way(&mut self, keys: &HashMap<String, String>) {
        for action in LATER_ACTIONS {
            let default = self.get(*action).to_string();
            let has_default = |name: &str| keys.get(name) == Some(&default);
            let is_taken = KEY_NAMES.iter().any(|(name, _)| has_default(name));
            if is_taken && !has_default(Self::name(*action)) {
                self.set(*action, NO_KEY);
            }
        }
    }

    /// What in `[keys]` has no effect, and why, in the order of the names. The board and
    /// `doctor` warn of it; everything else in the file counts.
    pub fn ignored(config: &Config) -> Vec<Message> {
        let (keymap, refused) = Self::bind(&config.keys);
        let is_action = |name: &str| KEY_NAMES.iter().any(|(action, _)| *action == name);
        let names = config.keys.keys().map(String::as_str);
        let unknown = names.filter(|name| !is_action(name));
        let unknown = unknown.map(|name| (name, config.unknown_key(name)));
        let refused = refused.iter().map(|Refused { name, holder }| {
            let value = &config.keys[*name];
            let entry = [name.to_string(), format!("{value:?}")];
            let why = match holder {
                None => Message::new(
                    "`[keys] {} = {}` has no effect: a key is a single character",
                    entry,
                ),
                Some(before) => {
                    // What had the key may have got another one after that.
                    let now = value.chars().next().and_then(|key| keymap.action_for(key));
                    let template = match now {
                        Some(_) => "`[keys] {} = {}` has no effect: this is the key of `{}`",
                        None => "`[keys] {} = {}` has no effect: this is the default key of `{}`",
                    };
                    let [name, value] = entry;
                    let holder = Self::name(now.unwrap_or(*before)).to_string();
                    Message::new(template, [name, value, holder])
                }
            };
            (*name, why)
        });
        let by_name: BTreeMap<&str, Message> = unknown.chain(refused).collect();
        by_name.into_values().collect()
    }

    /// The name of an action in `[keys]`.
    pub fn name(action: KeyAction) -> &'static str {
        let mut names = KEY_NAMES.iter();
        let name = names.find_map(|(name, named)| (*named == action).then_some(*name));
        name.expect("KEY_NAMES has every action")
    }

    /// All actions that `[keys]` can change, with their names there.
    #[cfg(test)]
    pub fn configurable() -> &'static [(&'static str, KeyAction)] {
        KEY_NAMES
    }

    pub fn action_for(&self, character: char) -> Option<KeyAction> {
        let actions = KEY_NAMES.iter().map(|(_, action)| *action);
        let mut actions = actions.filter(|_| character != NO_KEY);
        actions.find(|action| self.get(*action) == character)
    }

    pub fn get(&self, action: KeyAction) -> char {
        match action {
            KeyAction::NewItem => self.new_item,
            KeyAction::Edit => self.edit,
            KeyAction::Move => self.move_item,
            KeyAction::Start => self.start,
            KeyAction::Review => self.review,
            KeyAction::Diff => self.diff,
            KeyAction::Rework => self.rework,
            KeyAction::Prompt => self.prompt,
            KeyAction::Done => self.done,
            KeyAction::Block => self.block,
            KeyAction::Unblock => self.unblock,
            KeyAction::Rename => self.rename,
            KeyAction::Link => self.link,
            KeyAction::Unlink => self.unlink,
            KeyAction::Focus => self.focus,
            KeyAction::Plan => self.plan,
            KeyAction::Archive => self.archive,
            KeyAction::RankUp => self.rank_up,
            KeyAction::RankDown => self.rank_down,
            KeyAction::Mark => self.mark,
            KeyAction::Filter => self.filter,
            KeyAction::ClearFilter => self.clear_filter,
            KeyAction::Reload => self.reload,
            KeyAction::Help => self.help,
            KeyAction::Quit => self.quit,
            KeyAction::SprintStart => self.sprint_start,
            KeyAction::SprintEdit => self.sprint_edit,
            KeyAction::SprintClose => self.sprint_close,
            KeyAction::SprintHistory => self.sprint_history,
            KeyAction::Standup => self.standup,
            KeyAction::Planner => self.planner,
            KeyAction::ToggleCancelled => self.toggle_cancelled,
            KeyAction::ToggleArchived => self.toggle_archived,
            KeyAction::ToggleDetails => self.toggle_details,
            KeyAction::Burndown => self.burndown,
            KeyAction::Cfd => self.cfd,
            KeyAction::Swimlane => self.swimlane,
            KeyAction::SprintReview => self.sprint_review,
            KeyAction::Retro => self.retro,
            KeyAction::YourTurn => self.your_turn,
            KeyAction::Boards => self.boards,
            KeyAction::Depend => self.depend,
            KeyAction::FollowUps => self.follow_ups,
            KeyAction::Assign => self.assign,
            KeyAction::EditConfig => self.edit_config,
        }
    }

    /// The key of an action. `None` if it has none, or is bound to what no key sends, such as
    /// a tab: that arrives as a key of its own and not as a character.
    pub fn key(&self, action: KeyAction) -> Option<String> {
        match self.get(action) {
            ' ' => Some("Space".to_string()),
            character => (!character.is_control()).then(|| character.to_string()),
        }
    }

    /// The key of an action, as texts name it. Without one, they name the action as `[keys]`
    /// does, where it can get a key.
    pub fn label(&self, action: KeyAction) -> String {
        let key = self.key(action);
        key.unwrap_or_else(|| fill("`{}` (no key)", &[Self::name(action)]))
    }

    fn set(&mut self, action: KeyAction, character: char) {
        match action {
            KeyAction::NewItem => self.new_item = character,
            KeyAction::Edit => self.edit = character,
            KeyAction::Move => self.move_item = character,
            KeyAction::Start => self.start = character,
            KeyAction::Review => self.review = character,
            KeyAction::Diff => self.diff = character,
            KeyAction::Rework => self.rework = character,
            KeyAction::Prompt => self.prompt = character,
            KeyAction::Done => self.done = character,
            KeyAction::Block => self.block = character,
            KeyAction::Unblock => self.unblock = character,
            KeyAction::Rename => self.rename = character,
            KeyAction::Link => self.link = character,
            KeyAction::Unlink => self.unlink = character,
            KeyAction::Focus => self.focus = character,
            KeyAction::Plan => self.plan = character,
            KeyAction::Archive => self.archive = character,
            KeyAction::RankUp => self.rank_up = character,
            KeyAction::RankDown => self.rank_down = character,
            KeyAction::Mark => self.mark = character,
            KeyAction::Filter => self.filter = character,
            KeyAction::ClearFilter => self.clear_filter = character,
            KeyAction::Reload => self.reload = character,
            KeyAction::Help => self.help = character,
            KeyAction::Quit => self.quit = character,
            KeyAction::SprintStart => self.sprint_start = character,
            KeyAction::SprintEdit => self.sprint_edit = character,
            KeyAction::SprintClose => self.sprint_close = character,
            KeyAction::SprintHistory => self.sprint_history = character,
            KeyAction::Standup => self.standup = character,
            KeyAction::Planner => self.planner = character,
            KeyAction::ToggleCancelled => self.toggle_cancelled = character,
            KeyAction::ToggleArchived => self.toggle_archived = character,
            KeyAction::ToggleDetails => self.toggle_details = character,
            KeyAction::Burndown => self.burndown = character,
            KeyAction::Cfd => self.cfd = character,
            KeyAction::Swimlane => self.swimlane = character,
            KeyAction::SprintReview => self.sprint_review = character,
            KeyAction::Retro => self.retro = character,
            KeyAction::YourTurn => self.your_turn = character,
            KeyAction::Boards => self.boards = character,
            KeyAction::Depend => self.depend = character,
            KeyAction::FollowUps => self.follow_ups = character,
            KeyAction::Assign => self.assign = character,
            KeyAction::EditConfig => self.edit_config = character,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crossterm::event::{KeyCode, KeyModifiers};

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

    fn keys(keys: &[(&str, &str)]) -> HashMap<String, String> {
        let keys = keys
            .iter()
            .map(|(name, key)| (name.to_string(), key.to_string()));
        keys.collect()
    }

    fn bind(bound: &[(&str, &str)]) -> Keymap {
        Keymap::from_config(&keys(bound))
    }

    /// The keys of all actions, in the order of `KEY_NAMES`.
    fn all_keys(keymap: &Keymap) -> Vec<char> {
        let actions = KEY_NAMES.iter().map(|(_, action)| *action);
        actions.map(|action| keymap.get(action)).collect()
    }

    #[test]
    fn an_action_that_came_later_leaves_its_key_to_what_the_user_has_there() {
        for key in [',', 'M', 'o', 'O', 'a', 'y', 'i', 'w', 'T', 'D'] {
            let later = Keymap::default().action_for(key).expect("an action");
            assert!(LATER_ACTIONS.contains(&later), "{key}");
        }
        let earlier = KEY_NAMES.len() - LATER_ACTIONS.len();
        assert_eq!(earlier, 35, "add the new action to LATER_ACTIONS");

        for later in LATER_ACTIONS {
            let character = Keymap::default().get(*later);
            let (name, key) = (Keymap::name(*later), &*character.to_string());
            for (other, action) in KEY_NAMES.iter().filter(|(other, _)| *other != name) {
                for (bound, holder, moved) in [
                    (&[(*other, key)][..], action, None),
                    (&[(*other, key), (name, "x")], action, Some("x")),
                    // It cannot get this one, so it has not moved.
                    (&[(*other, key), (name, "?")], action, None),
                    (&[(*other, key), (name, "F5")], action, None),
                    // Both were chosen, and only one can have it.
                    (&[(*other, key), (name, key)], later, Some(key)),
                ] {
                    let keymap = bind(bound);
                    assert_eq!(keymap.action_for(character), Some(*holder), "{bound:?}");
                    assert_eq!(keymap.key(*later).as_deref(), moved, "{bound:?}");
                }
            }
            // Nobody else wants the key.
            for bound in [&[][..], &[("no_action", key)], &[(name, "F5")]] {
                assert_eq!(bind(bound).action_for(character), Some(*later), "{bound:?}");
            }
            assert_eq!(bind(&[(name, "x")]).action_for(character), None);
        }
        // Two of them can change places.
        let keymap = bind(&[("rework", "i"), ("toggle_details", "w")]);
        assert_eq!(keymap.action_for('i'), Some(KeyAction::Rework));
        assert_eq!(keymap.action_for('w'), Some(KeyAction::ToggleDetails));
    }

    #[test]
    fn nothing_else_changes_the_keys_of_the_other_actions() {
        let default = all_keys(&Keymap::default());
        let is_later = |action| LATER_ACTIONS.contains(&action);
        for (index, (name, action)) in KEY_NAMES.iter().enumerate() {
            let mut moved = default.clone();
            moved[index] = 'x';
            assert_eq!(all_keys(&bind(&[(name, "x")])), moved, "{name}");
            for (_, holder) in KEY_NAMES.iter().filter(|(_, holder)| !is_later(*holder)) {
                let key = Keymap::default().get(*holder).to_string();
                let bound = [(*name, &*key)];
                assert_eq!(all_keys(&bind(&bound)), default, "{bound:?}");
            }
            assert_eq!(Keymap::default().get(*action), default[index]);
        }
        for (bound, action, key) in [
            // The first one in `KEY_NAMES` gets it.
            (&[("start", "x"), ("rework", "x")], KeyAction::Rework, "x"),
            (&[("start", "x"), ("rework", "x")], KeyAction::Start, "s"),
            (&[("start", "x"), ("diff", "x")], KeyAction::Start, "x"),
            (&[("start", "x"), ("diff", "x")], KeyAction::Diff, "D"),
            // `e` is free only after `new_item` had its turn, and before `start` has it.
            (&[("new_item", "e"), ("edit", "x")], KeyAction::NewItem, "n"),
            (&[("start", "e"), ("edit", "x")], KeyAction::Start, "e"),
        ] {
            assert_eq!(bind(bound).key(action).as_deref(), Some(key), "{bound:?}");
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
            // `edit` has moved away by the time that somebody reads this.
            (
                &[("new_item", "e"), ("edit", "x")],
                "`[keys] new_item = \"e\"` has no effect: this is the default key of `edit`",
                "`[keys] new_item = \"e\"` 不生效：这是 `edit` 的默认按键",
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

    #[test]
    fn conflicting_keybindings_keep_the_default() {
        let keymap = bind(&[("new_item", "e")]);
        assert_eq!(keymap.action_for('e'), Some(KeyAction::Edit));
        assert_eq!(keymap.action_for('n'), Some(KeyAction::NewItem));
    }
}
