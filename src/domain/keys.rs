//! Configurable single-key bindings for board actions: which key of `[keys]` each action has,
//! shared by the board and the Facilitator's reminders.

use std::collections::HashMap;

use super::Assignment;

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
    ToggleExpand,
    Burndown,
    Cfd,
    Flow,
    Swimlane,
    SprintReview,
    Retro,
    YourTurn,
    Boards,
    Depend,
    FollowUps,
    Assign,
    EditConfig,
    Push,
}

impl KeyAction {
    /// The action that starts an agent again that waits before it takes the work of
    /// `assignment`.
    pub fn for_assignment(assignment: Assignment) -> Self {
        match assignment {
            Assignment::Start => Self::Start,
            Assignment::Rework => Self::Rework,
            Assignment::Review => Self::Review,
            Assignment::Finalize => Self::Done,
        }
    }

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
            | Self::ToggleExpand
            | Self::Burndown
            | Self::Cfd
            | Self::Flow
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
            | Self::Planner
            | Self::Push => false,
        }
    }
}

impl KeyAction {
    /// Whether this computer can have the Main Machine do this on a Joined Board, if the settings
    /// of that one allow it. What is missing is up to the agents there, or is not about an item.
    pub fn can_be_asked_for(self) -> bool {
        matches!(
            self,
            Self::NewItem
                | Self::Edit
                | Self::Rework
                | Self::Done
                | Self::Move
                | Self::Block
                | Self::Unblock
                | Self::Plan
                | Self::RankUp
                | Self::RankDown
                | Self::Archive
                | Self::Depend
        )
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
    toggle_expand: char,
    burndown: char,
    cfd: char,
    flow: char,
    swimlane: char,
    sprint_review: char,
    retro: char,
    your_turn: char,
    boards: char,
    depend: char,
    follow_ups: char,
    assign: char,
    edit_config: char,
    push: char,
}

/// No key sends this, so an action that is bound to it has none.
pub(crate) const NO_KEY: char = '\0';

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
            toggle_expand: 'z',
            burndown: 'B',
            cfd: 'F',
            flow: 'Q',
            swimlane: 'W',
            sprint_review: 'I',
            retro: 'T',
            your_turn: 'y',
            boards: 'o',
            depend: 'a',
            follow_ups: 'O',
            assign: 'M',
            edit_config: ',',
            push: '>',
        }
    }
}

/// The actions that came after version 0.3.0, whose users may have bound something else to these
/// keys; see [`Keymap::give_way`]. Every new action belongs here.
const LATER_ACTIONS: &[KeyAction] = &[
    KeyAction::Push,
    KeyAction::Flow,
    KeyAction::EditConfig,
    KeyAction::Assign,
    KeyAction::Boards,
    KeyAction::FollowUps,
    KeyAction::Depend,
    KeyAction::YourTurn,
    KeyAction::ToggleDetails,
    KeyAction::ToggleExpand,
    KeyAction::Rework,
    KeyAction::Retro,
    KeyAction::Diff,
];

/// If two actions are bound to the same key, this order decides which one gets it, see
/// [`Keymap::bind`]. So a change of the order changes the keys of users.
pub(crate) const KEY_NAMES: &[(&str, KeyAction)] = &[
    ("push", KeyAction::Push),
    ("flow", KeyAction::Flow),
    ("edit_config", KeyAction::EditConfig),
    ("assign", KeyAction::Assign),
    ("boards", KeyAction::Boards),
    ("follow_ups", KeyAction::FollowUps),
    ("depend", KeyAction::Depend),
    ("your_turn", KeyAction::YourTurn),
    ("toggle_details", KeyAction::ToggleDetails),
    ("toggle_expand", KeyAction::ToggleExpand),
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
    /// Apply valid single-character overrides from `[keys]`. A character that another action
    /// has is ignored, so that every action stays reachable. The board and `doctor` say what
    /// that was.
    pub fn from_config(keys: &HashMap<String, String>) -> Self {
        Self::bind(keys).0
    }

    /// The keys, and the names of the entries that have no effect.
    ///
    /// All actions that are to move leave their keys before the first one gets its new key, so
    /// one can have the key that another one leaves, and two can change places. One that cannot
    /// get its new key does not move: it is back on its own, which nobody else can have then.
    pub(crate) fn bind(keys: &HashMap<String, String>) -> (Self, Vec<&'static str>) {
        let mut keymap = Self::default();
        keymap.give_way(keys);
        let mut refused = Vec::new();
        let mut moves = Vec::new();
        for (name, action) in KEY_NAMES {
            let Some(value) = keys.get(*name) else {
                continue;
            };
            match single_character(value) {
                None => refused.push(*name),
                Some(character) if character == keymap.get(*action) => {}
                Some(character) => moves.push((*name, *action, character)),
            }
        }
        // The first one that wants a key gets it. The actions after the one that leaves the key
        // come before those in front of it: up to 0.3.0, only they could have it, and an update
        // must not take it away from them.
        let place = |action| KEY_NAMES.iter().position(|(_, named)| *named == action);
        moves.sort_by_key(|(_, action, character)| {
            let leaves = keymap.action_for(*character);
            leaves.is_some_and(|leaves| place(*action) < place(leaves))
        });
        loop {
            let mut moved = keymap.clone();
            for (_, action, _) in &moves {
                moved.set(*action, NO_KEY);
            }
            let conflict = moves.iter().position(|(_, action, character)| {
                let is_free = moved.action_for(*character).is_none();
                if is_free {
                    moved.set(*action, *character);
                }
                !is_free
            });
            let Some(conflict) = conflict else {
                return (moved, refused);
            };
            refused.push(moves.remove(conflict).0);
        }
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

    /// The character of `[keys] quit`, or `None` when it has no key.
    pub fn quit_key(&self) -> Option<char> {
        (self.quit != NO_KEY).then_some(self.quit)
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
            KeyAction::ToggleExpand => self.toggle_expand,
            KeyAction::Burndown => self.burndown,
            KeyAction::Cfd => self.cfd,
            KeyAction::Flow => self.flow,
            KeyAction::Swimlane => self.swimlane,
            KeyAction::SprintReview => self.sprint_review,
            KeyAction::Retro => self.retro,
            KeyAction::YourTurn => self.your_turn,
            KeyAction::Boards => self.boards,
            KeyAction::Depend => self.depend,
            KeyAction::FollowUps => self.follow_ups,
            KeyAction::Assign => self.assign,
            KeyAction::EditConfig => self.edit_config,
            KeyAction::Push => self.push,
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
            KeyAction::ToggleExpand => self.toggle_expand = character,
            KeyAction::Burndown => self.burndown = character,
            KeyAction::Cfd => self.cfd = character,
            KeyAction::Flow => self.flow = character,
            KeyAction::Swimlane => self.swimlane = character,
            KeyAction::SprintReview => self.sprint_review = character,
            KeyAction::Retro => self.retro = character,
            KeyAction::YourTurn => self.your_turn = character,
            KeyAction::Boards => self.boards = character,
            KeyAction::Depend => self.depend = character,
            KeyAction::FollowUps => self.follow_ups = character,
            KeyAction::Assign => self.assign = character,
            KeyAction::EditConfig => self.edit_config = character,
            KeyAction::Push => self.push = character,
        }
    }
}

/// The key that a value under `[keys]` stands for. `None` if it is not a single character.
pub(crate) fn single_character(value: &str) -> Option<char> {
    let mut characters = value.chars();
    let character = characters.next()?;
    characters.next().is_none().then_some(character)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        for key in ['>', ',', 'M', 'o', 'O', 'a', 'y', 'i', 'w', 'T', 'D'] {
            let later = Keymap::default().action_for(key).expect("an action");
            assert!(LATER_ACTIONS.contains(&later), "{key}");
        }
        let earlier = KEY_NAMES.len() - LATER_ACTIONS.len();
        assert_eq!(earlier, 35, "add the new action to LATER_ACTIONS");

        for later in LATER_ACTIONS {
            let character = Keymap::default().get(*later);
            let (name, key) = (Keymap::name(*later), &*character.to_string());
            for (other, action) in KEY_NAMES.iter().filter(|(other, _)| *other != name) {
                let taken = if *other == "help" { "q" } else { "?" };
                for (bound, holder, moved) in [
                    (&[(*other, key)][..], action, None),
                    (&[(*other, key), (name, "x")], action, Some("x")),
                    // It cannot get this one, so it has not moved.
                    (&[(*other, key), (name, taken)], action, None),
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
        ] {
            assert_eq!(bind(bound).key(action).as_deref(), Some(key), "{bound:?}");
        }
    }

    #[test]
    fn an_action_that_cannot_move_keeps_its_key() {
        for (bound, moved) in [
            // `?` belongs to `help`, so `edit` stays on `e`, and `new_item` on `n`.
            (&[("new_item", "e"), ("edit", "?")][..], &[][..]),
            (&[("start", "n"), ("new_item", "e"), ("edit", "?")], &[]),
            (&[("start", "e"), ("edit", "F5")], &[]),
            // Only one of them gets `x`, and the other one is still on `s`.
            (
                &[("done", "s"), ("start", "x"), ("rework", "x")],
                &[(KeyAction::Rework, 'x')],
            ),
            // Two change places, and a third one wants one of the keys.
            (
                &[("start", "e"), ("edit", "s"), ("move", "s")],
                &[(KeyAction::Start, 'e'), (KeyAction::Edit, 's')],
            ),
        ] {
            let mut expected = Keymap::default();
            for (action, key) in moved {
                expected.set(*action, *key);
            }
            assert_eq!(all_keys(&bind(bound)), all_keys(&expected), "{bound:?}");
        }
    }

    #[test]
    fn conflicting_keybindings_keep_the_default() {
        let keymap = bind(&[("new_item", "e")]);
        assert_eq!(keymap.action_for('e'), Some(KeyAction::Edit));
        assert_eq!(keymap.action_for('n'), Some(KeyAction::NewItem));
    }
}
