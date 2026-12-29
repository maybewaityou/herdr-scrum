//! Configurable single-key bindings for board actions.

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

/// Overrides are applied in this order.
const KEY_NAMES: &[(&str, KeyAction)] = &[
    // First, because they came later than the others, the latest one on top: once
    // they are bound elsewhere, an action that a user had on `,`, `M`, `o`, `O`, `a`, `y`,
    // `i`, `w` or `T` before keeps that key. For `,` they need not do that; see
    // `Keymap::give_way`.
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

impl Keymap {
    /// Apply valid single-character overrides from `[keys]`. A character
    /// already used by another action is ignored, so defaults stay reachable.
    pub fn from_config(keys: &std::collections::HashMap<String, String>) -> Self {
        let mut keymap = Self::default();
        keymap.give_way(keys);
        for (name, action) in KEY_NAMES {
            let Some(value) = keys.get(*name) else {
                continue;
            };
            let mut chars = value.chars();
            let (Some(character), None) = (chars.next(), chars.next()) else {
                continue;
            };
            if keymap
                .action_for(character)
                .is_none_or(|current| current == *action)
            {
                keymap.set(*action, character);
            }
        }
        keymap
    }

    /// Leave `,` to the action that the user has bound to it, unless they have chosen it for
    /// the config file. That one is used least, and has no key until they give it another.
    fn give_way(&mut self, keys: &std::collections::HashMap<String, String>) {
        let default = self.edit_config.to_string();
        let is_default = |name: &str| keys.get(name) == Some(&default);
        let is_taken = KEY_NAMES.iter().any(|(name, _)| is_default(name));
        if is_taken && !is_default("edit_config") {
            self.edit_config = NO_KEY;
        }
    }

    /// All actions that `[keys]` can change, with their names there.
    #[cfg(test)]
    pub fn configurable() -> &'static [(&'static str, KeyAction)] {
        KEY_NAMES
    }

    pub fn action_for(&self, character: char) -> Option<KeyAction> {
        KEY_NAMES
            .iter()
            .find(|(_, action)| self.get(*action) == character)
            .map(|(_, action)| *action)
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

    /// The key of an action. `None` if it is bound to what no key sends, such as a tab:
    /// that arrives as a key of its own and not as a character.
    pub fn key(&self, action: KeyAction) -> Option<String> {
        (!self.get(action).is_control()).then(|| self.label(action))
    }

    /// The key of an action, as texts name it.
    pub fn label(&self, action: KeyAction) -> String {
        match self.get(action) {
            ' ' => "Space".to_string(),
            character => character.to_string(),
        }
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

    #[test]
    fn custom_keybindings_replace_defaults() {
        let mut app = test_app();
        let mut keys = std::collections::HashMap::new();
        keys.insert("new_item".to_string(), "N".to_string());
        app.view.keymap = Keymap::from_config(&keys);

        app.handle_key(KeyCode::Char('N'), KeyModifiers::NONE);
        assert!(app.view.new_item.is_some(), "the override opens the form");

        app.view.new_item = None;
        app.handle_key(KeyCode::Char('n'), KeyModifiers::NONE);
        assert!(
            app.view.new_item.is_none(),
            "the old default no longer opens the form"
        );
    }

    #[test]
    fn the_key_of_a_later_action_is_free_once_that_moves() {
        let bind = |keys: &[(&str, &str)], character| {
            let keys = keys
                .iter()
                .map(|(name, key)| (name.to_string(), key.to_string()));
            Keymap::from_config(&keys.collect()).action_for(character)
        };
        for (key, later, moved) in [
            ("w", "rework", KeyAction::Rework),
            ("T", "retro", KeyAction::Retro),
            ("i", "toggle_details", KeyAction::ToggleDetails),
            ("y", "your_turn", KeyAction::YourTurn),
            ("o", "boards", KeyAction::Boards),
            ("a", "depend", KeyAction::Depend),
            ("O", "follow_ups", KeyAction::FollowUps),
            ("M", "assign", KeyAction::Assign),
        ] {
            let character = key.chars().next().unwrap();
            for (name, action) in [("start", KeyAction::Start), ("done", KeyAction::Done)] {
                assert_eq!(bind(&[(name, key)], character), Some(moved));
                assert_eq!(bind(&[(name, key), (later, "x")], character), Some(action));
            }
        }
        // Even one of the other late actions.
        let keys = [("rework", "i"), ("toggle_details", "x")];
        assert_eq!(bind(&keys, 'i'), Some(KeyAction::Rework));
    }

    #[test]
    fn the_config_file_leaves_its_key_to_an_action_that_the_user_has_there() {
        let bind = |keys: &[(&str, &str)]| {
            let keys = keys
                .iter()
                .map(|(name, key)| (name.to_string(), key.to_string()));
            Keymap::from_config(&keys.collect())
        };
        let (config, start) = (KeyAction::EditConfig, KeyAction::Start);
        for (keys, action, key) in [
            (&[][..], config, Some(",")),
            (&[("start", ",")], start, None),
            (&[("start", ","), ("edit_config", "x")], start, Some("x")),
            // `e` is taken, so this is as if it was not there.
            (&[("start", ","), ("edit_config", "e")], start, None),
            // Both were chosen, and only one can have it.
            (&[("start", ","), ("edit_config", ",")], config, Some(",")),
            (&[("no_action", ",")], config, Some(",")),
        ] {
            let keymap = bind(keys);
            assert_eq!(keymap.action_for(','), Some(action), "{keys:?}");
            assert_eq!(keymap.key(config).as_deref(), key, "{keys:?}");
        }
        assert_eq!(bind(&[("edit_config", "x")]).action_for(','), None);
    }

    #[test]
    fn conflicting_keybindings_keep_the_default() {
        let mut keys = std::collections::HashMap::new();
        keys.insert("new_item".to_string(), "e".to_string());
        let keymap = Keymap::from_config(&keys);
        assert_eq!(keymap.action_for('e'), Some(KeyAction::Edit));
        assert_eq!(keymap.action_for('n'), Some(KeyAction::NewItem));
    }
}
