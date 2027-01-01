//! Assigning items to a Machine.

use std::collections::{BTreeMap, BTreeSet};

use crossterm::event::{KeyCode, KeyModifiers};

use super::App;
use super::away::is_away_key;
use super::machine_form::is_look_key;
use crate::config::MachineConfig;
use crate::domain::machine_name;
use crate::service::assign_items;
use crate::service::base_branches::{Place, base_elsewhere};
use crate::store::StoreError;
use crate::tui::ui::status_text;

/// Why the Base Branch of a Machine did not follow, for the list of the Machines.
#[derive(Debug, Clone)]
pub struct MachineBranch {
    /// The Base Branch of the board on its Main Machine.
    pub branch: String,
    pub place: Place,
}

/// The items that `M` was pressed for, and what they can be assigned to: a Machine that the
/// Hub or else the board knows, one whose name is typed, or none any more.
#[derive(Debug, Clone)]
pub struct MachinePicker {
    pub item_keys: Vec<String>,
    /// In alphabetical order.
    pub known: Vec<String>,
    /// Those that the items are assigned to now.
    pub current: BTreeSet<String>,
    /// The name of a new Machine, or a part of a known one.
    pub input: String,
    /// Row among the [`Self::choices`].
    pub selected: usize,
    /// The Hub knows all Machines there are, so a new name is none of them.
    pub only_known: bool,
    /// What the human wants of them.
    pub settings: BTreeMap<String, MachineConfig>,
    /// The Machines whose Base Branch did not follow, by their names.
    pub branches: BTreeMap<String, MachineBranch>,
}

/// A row in the list of a [`MachinePicker`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MachineChoice<'a> {
    Known(&'a str),
    New(&'a str),
    /// The items are not assigned any more.
    Nobody,
}

impl MachinePicker {
    pub fn new(item_keys: Vec<String>, known: BTreeSet<String>, current: BTreeSet<String>) -> Self {
        let mut picker = Self {
            item_keys,
            known: known.into_iter().collect(),
            current,
            input: String::new(),
            selected: 0,
            only_known: false,
            settings: BTreeMap::new(),
            branches: BTreeMap::new(),
        };
        let is_current = |choice: &MachineChoice<'_>| match choice {
            MachineChoice::Known(name) => picker.current.contains(*name),
            MachineChoice::New(_) | MachineChoice::Nobody => false,
        };
        let row = picker.choices().iter().position(is_current);
        picker.selected = row.unwrap_or(0);
        picker
    }

    /// The known names with the text of the input in them, and that text if it could be the
    /// name of another Machine and those here are not all.
    pub fn choices(&self) -> Vec<MachineChoice<'_>> {
        let text = self.input.trim();
        let part = text.to_lowercase();
        let known = self.known.iter().filter(|name| {
            name.contains(&part)
                || self
                    .alias(name)
                    .is_some_and(|alias| alias.to_lowercase().contains(&part))
        });
        let mut choices: Vec<_> = known.map(|name| MachineChoice::Known(name)).collect();
        if text.is_empty() {
            if !self.current.is_empty() {
                choices.push(MachineChoice::Nobody);
            }
        } else if !self.only_known
            && machine_name(text).is_ok()
            && !self.known.iter().any(|name| name == text)
            && !self.known.iter().any(|name| {
                self.alias(name)
                    .is_some_and(|alias| alias.eq_ignore_ascii_case(text))
            })
        {
            choices.push(MachineChoice::New(text));
        }
        choices
    }

    /// The alias of the Machine `name`, if it has one in the settings of the list.
    fn alias(&self, name: &str) -> Option<&str> {
        self.settings.get(name)?.alias.as_deref()
    }

    /// The Machine that is selected, if it is not a new one.
    pub fn known(&self) -> Option<&str> {
        match self.choices().get(self.selected)? {
            MachineChoice::Known(name) => Some(name),
            MachineChoice::New(_) | MachineChoice::Nobody => None,
        }
    }

    /// Whether the input leads to no Machine: it is no name, nor a part of a known one.
    pub fn is_refused(&self) -> bool {
        !self.input.trim().is_empty() && self.choices().is_empty()
    }

    /// Show all Machines again, with this one selected.
    pub(super) fn show(&mut self, name: &str) {
        self.input.clear();
        let row = self.known.iter().position(|known| known == name);
        self.selected = row.unwrap_or(0);
    }

    fn select(&mut self, step: isize) {
        let rows = self.choices().len();
        if rows > 0 {
            self.selected = (self.selected + rows).saturating_add_signed(step) % rows;
        }
    }

    /// Select the Machine whose whole name is in the input, or else the first one shown.
    pub(super) fn input_changed(&mut self) {
        let name = self.input.trim();
        let choices = self.choices();
        let row = choices.iter().position(|choice| match choice {
            MachineChoice::Known(known) => {
                known.eq_ignore_ascii_case(name)
                    || self
                        .alias(known)
                        .is_some_and(|alias| alias.eq_ignore_ascii_case(name))
            }
            MachineChoice::New(_) | MachineChoice::Nobody => false,
        });
        self.selected = row.unwrap_or(0);
    }
}

impl App {
    /// Choose a Machine for the marked items, or else for the selected one. If that is at
    /// another Machine now, it first has to be taken back.
    pub(super) fn open_machines(&mut self) {
        if self.guard_read_only() {
            return;
        }
        if self.view.marked.is_empty()
            && let Some(item) = self.view.selected_item().cloned()
            && self.ask_to_take_back(&item)
        {
            return;
        }
        let keys = if self.view.marked.is_empty() {
            let selected = self.view.selected_item();
            selected.map(|item| item.key.clone()).into_iter().collect()
        } else {
            self.marked_in_order()
        };
        if keys.is_empty() {
            self.view.error(status_text!("no item selected"));
            return;
        }
        match self.machine_picker(keys) {
            Ok(picker) => self.view.machine_picker = Some(picker),
            Err(error) => self.view.error(status_text!("assign: {}", error)),
        }
    }

    fn machine_picker(&self, keys: Vec<String>) -> Result<MachinePicker, StoreError> {
        let mut current = BTreeSet::new();
        for key in &keys {
            let item = self.store.get_item(self.board.id, key)?;
            current.extend(item.and_then(|item| item.machine));
        }
        let known = self.store.known_machines(self.board.id)?;
        let mut branches = BTreeMap::new();
        if let Some(shared) = self.store.shared_board(self.board.id)?
            && let Ok(Some(base)) = base_elsewhere(&self.store, &shared, &self.config)
        {
            for (name, place) in base.machines {
                if place.not_followed.is_some() {
                    branches.insert(
                        name,
                        MachineBranch {
                            branch: base.branch.clone(),
                            place,
                        },
                    );
                }
            }
        }
        Ok(MachinePicker {
            only_known: self.store.hub()?.is_some(),
            settings: self.config.machines.clone(),
            branches,
            ..MachinePicker::new(keys, known, current)
        })
    }

    pub(super) fn key_machines(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        let Some(picker) = &mut self.view.machine_picker else {
            return;
        };
        match code {
            KeyCode::Esc => {
                self.view.machine_picker = None;
                self.view
                    .info(status_text!("the assignment stays as it is"));
            }
            KeyCode::Enter => self.assign_to_selected_machine(),
            KeyCode::Up => picker.select(-1),
            KeyCode::Down => picker.select(1),
            _ if is_away_key(code, modifiers) => {
                // One that nobody knows can only be assigned to.
                if let Some(name) = picker.known().map(str::to_string) {
                    self.send_away_or_call_back(&name);
                }
            }
            _ if is_look_key(code, modifiers) => match picker.known().map(str::to_string) {
                Some(name) => self.open_machine_form(&name),
                None => self
                    .view
                    .error(status_text!("choose a machine from the list first")),
            },
            KeyCode::Char('u') if modifiers.contains(KeyModifiers::CONTROL) => {
                picker.input.clear();
                picker.input_changed();
            }
            KeyCode::Backspace => {
                picker.input.pop();
                picker.input_changed();
            }
            KeyCode::Char(character) => {
                picker.input.push(character);
                picker.input_changed();
            }
            _ => {}
        }
    }

    fn assign_to_selected_machine(&mut self) {
        let Some(picker) = &self.view.machine_picker else {
            return;
        };
        let machine = match picker.choices().get(picker.selected) {
            Some(MachineChoice::Known(name) | MachineChoice::New(name)) => Some(name.to_string()),
            Some(MachineChoice::Nobody) => None,
            // Nothing to choose yet, and the overlay says what a name has to look like.
            None => return,
        };
        let keys = picker.item_keys.clone();
        self.view.machine_picker = None;
        let (store, board, config) = (&mut self.store, &self.board, &self.config);
        let assigned = assign_items(store, board, config, &keys, machine.as_deref());
        if let Err(error) = assigned {
            let reason = self.explain(&error);
            self.view.error(status_text!("assign: {}", reason));
            return;
        }
        self.view.marked.clear();
        let shown = machine
            .as_deref()
            .map(|name| self.view.display_name(name).to_string());
        self.view.info(match (&keys[..], machine.as_deref()) {
            ([key], Some(_)) => {
                status_text!(
                    "{} is assigned to {}",
                    key,
                    shown.as_deref().unwrap_or_default()
                )
            }
            ([key], None) => status_text!("{} is not assigned to a machine any more", key),
            (keys, Some(_)) => status_text!(
                "{} item(s) assigned to {}",
                keys.len(),
                shown.as_deref().unwrap_or_default()
            ),
            (keys, None) => status_text!(
                "{} item(s) are not assigned to a machine any more",
                keys.len()
            ),
        });
        self.reload_requested = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use jiff::{SignedDuration, Timestamp};

    use crate::config::Config;
    use crate::domain::{Absence, EventKind, HubLink, Status};
    use crate::store::{Store, connect_to_sample_hub};
    use crate::tui::app::test_support::*;
    use crate::tui::app::view::{Modal, SprintView};
    use crate::tui::ui;

    fn press(app: &mut App, code: KeyCode) {
        app.handle_key(code, KeyModifiers::NONE);
    }

    fn write(app: &mut App, text: &str) {
        for character in text.chars() {
            press(app, KeyCode::Char(character));
        }
    }

    /// Items S-1, S-2 and so on that are assigned to these machines, with S-1 selected.
    fn board(machines: &[Option<&str>]) -> App {
        let mut app = test_app();
        for machine in machines {
            let mut new = sample_new_item("work");
            new.machine = machine.map(str::to_string);
            app.store
                .create_item(app.board.id, &new, None)
                .expect("item");
        }
        load_all_items(&mut app);
        app.select_item("S-1");
        app
    }

    fn picker(app: &App) -> &MachinePicker {
        app.view.machine_picker.as_ref().expect("the list")
    }

    fn chosen(app: &App) -> Option<MachineChoice<'_>> {
        let picker = picker(app);
        picker.choices().get(picker.selected).copied()
    }

    /// The machines of all items, in the order of their keys.
    fn machines(app: &App) -> Vec<Option<String>> {
        let keys = 1..=app.view.items.len();
        let item = |key| app.store.get_item(app.board.id, &format!("S-{key}"));
        keys.map(|key| item(key).unwrap().unwrap().machine)
            .collect()
    }

    fn named(names: &[&str]) -> Vec<Option<String>> {
        let name = |name: &&str| (!name.is_empty()).then(|| name.to_string());
        names.iter().map(name).collect()
    }

    #[test]
    fn the_selected_item_is_assigned_reassigned_and_taken_back() {
        let mut app = board(&[None, None]);
        press(&mut app, KeyCode::Char('M'));
        // Nobody has named a machine yet.
        assert_eq!(chosen(&app), None);
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.view.active_modal(), Some(Modal::Machines));

        write(&mut app, "mini");
        assert_eq!(chosen(&app), Some(MachineChoice::New("mini")));
        press(&mut app, KeyCode::Enter);
        assert!(app.view.machine_picker.is_none());
        assert_eq!(app.view.status, "S-1 is assigned to mini");
        assert_eq!(machines(&app), named(&["mini", ""]));
        assert!(app.reload_requested);
        app.reload();
        assert_eq!(app.view.machines, ["mini".to_string()].into());

        press(&mut app, KeyCode::Char('M'));
        assert_eq!(chosen(&app), Some(MachineChoice::Known("mini")));
        write(&mut app, "air");
        ui::in_chinese(|| press(&mut app, KeyCode::Enter));
        assert_eq!(app.view.status, "S-1 已分配给 air");
        assert_eq!(machines(&app), named(&["air", ""]));

        // The one that it had is still there to choose, and so is none.
        app.reload();
        press(&mut app, KeyCode::Char('M'));
        let choices = [
            MachineChoice::Known("air"),
            MachineChoice::Known("mini"),
            MachineChoice::Nobody,
        ];
        assert_eq!(picker(&app).choices(), choices);
        press(&mut app, KeyCode::Up);
        press(&mut app, KeyCode::Enter);
        let status = "S-1 is not assigned to a machine any more";
        assert_eq!(app.view.status, status);
        assert_eq!(machines(&app), named(&["", ""]));

        let item = app.store.get_item(app.board.id, "S-1").unwrap().unwrap();
        let events = app.store.events_for_item(item.id).unwrap().into_iter();
        let events = events.filter(|event| event.is(EventKind::MachineChanged));
        let notes: Vec<_> = events.filter_map(|event| event.note).collect();
        assert_eq!(
            notes,
            [
                "assigned to mini",
                "reassigned from mini to air",
                "no longer assigned to air"
            ]
        );
    }

    #[test]
    fn with_marks_all_marked_items_are_assigned() {
        let mut app = board(&[None, Some("air"), Some("mini"), None]);
        let mark = |app: &mut App| {
            app.view.marked = ["S-1", "S-2", "S-3"].map(str::to_string).into();
        };
        // Whatever is selected.
        app.select_item("S-4");
        mark(&mut app);
        press(&mut app, KeyCode::Char('M'));
        assert_eq!(picker(&app).item_keys, ["S-1", "S-2", "S-3"]);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.view.status, "3 item(s) assigned to mini");
        assert_eq!(machines(&app), named(&["mini", "mini", "mini", ""]));
        assert!(app.view.marked.is_empty());

        app.reload();
        mark(&mut app);
        press(&mut app, KeyCode::Char('M'));
        press(&mut app, KeyCode::Up);
        press(&mut app, KeyCode::Up);
        assert_eq!(chosen(&app), Some(MachineChoice::Nobody));
        ui::in_chinese(|| press(&mut app, KeyCode::Enter));
        assert_eq!(app.view.status, "已取消 3 项的分配");
        assert_eq!(machines(&app), named(&["", "", "", ""]));
    }

    /// One that cannot be assigned keeps the others from it, and the marks stay.
    #[test]
    fn marked_items_are_assigned_together_or_not_at_all() {
        let mut app = board(&[None, None]);
        app.store
            .link_item(app.board.id, "S-2", None, Some("w1:p1"), None, None)
            .expect("link");
        app.view.marked = ["S-1", "S-2"].map(str::to_string).into();
        press(&mut app, KeyCode::Char('M'));
        write(&mut app, "mini");
        press(&mut app, KeyCode::Enter);
        assert!(app.view.status_is_error);
        assert_eq!(machines(&app), named(&["", ""]));
        assert_eq!(app.view.marked.len(), 2);
    }

    #[test]
    fn typing_finds_a_known_name_or_makes_a_new_one() {
        use MachineChoice::{Known, New};

        let mut app = board(&[Some("m4-mini"), Some("mini"), Some("vps")]);
        for (text, choices, selected) in [
            ("vp", &[Known("vps"), New("vp")][..], 0),
            // The whole name comes before one that only has it as a part.
            ("mini", &[Known("m4-mini"), Known("mini")], 1),
            (" mini ", &[Known("m4-mini"), Known("mini")], 1),
            ("mini-2", &[New("mini-2")], 0),
            ("Mini", &[Known("m4-mini"), Known("mini")], 1),
            ("Mac", &[], 0),
        ] {
            press(&mut app, KeyCode::Char('M'));
            write(&mut app, text);
            assert_eq!(picker(&app).choices(), choices, "{text}");
            assert_eq!(picker(&app).selected, selected, "{text}");
            assert_eq!(picker(&app).is_refused(), text == "Mac", "{text}");
            app.handle_key(KeyCode::Char('u'), KeyModifiers::CONTROL);
            app.handle_paste(text);
            assert_eq!(picker(&app).choices(), choices, "{text}");
            assert_eq!(picker(&app).selected, selected, "{text}");
            app.view.machine_picker = None;
        }

        // Without a name to choose, nothing happens.
        press(&mut app, KeyCode::Char('M'));
        write(&mut app, "Mac");
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.view.active_modal(), Some(Modal::Machines));
        assert_eq!(machines(&app), named(&["m4-mini", "mini", "vps"]));
    }

    #[test]
    fn assigning_says_the_alias_and_keeps_the_real_name_on_the_item() {
        let mut app = board(&[None]);
        app.config = toml::from_str("[machines.air]\nalias = \"主机\"\n").expect("config");
        app.reload();
        press(&mut app, KeyCode::Char('M'));
        write(&mut app, "air");
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.view.status, "S-1 is assigned to 主机");
        assert_eq!(machines(&app), named(&["air"]));
        let history = app
            .store
            .events_for_item(app.view.items[0].id)
            .expect("history");
        let note = history.last().and_then(|event| event.note.as_deref());
        assert_eq!(note, Some("assigned to air"));
    }

    #[test]
    fn typing_finds_a_machine_by_its_alias() {
        use MachineChoice::Known;

        let mut app = board(&[Some("m4-mini"), Some("mini"), Some("vps")]);
        app.config = toml::from_str("[machines.mini]\nalias = \"M6 主机\"\n").expect("config");
        app.reload();
        press(&mut app, KeyCode::Char('M'));
        for (text, choices, selected) in [
            ("主机", &[Known("mini")][..], 0),
            ("M6", &[Known("mini")], 0),
            ("mini", &[Known("m4-mini"), Known("mini")], 1),
        ] {
            write(&mut app, text);
            assert_eq!(picker(&app).choices(), choices, "{text}");
            assert_eq!(picker(&app).selected, selected, "{text}");
            app.handle_key(KeyCode::Char('u'), KeyModifiers::CONTROL);
        }
    }

    #[test]
    fn with_a_hub_there_are_only_its_machines_to_choose_from() {
        use MachineChoice::{Known, Nobody};

        let mut app = board(&[Some("old"), None]);
        connect_to_sample_hub(&mut app.store);
        app.reload();
        let all = ["air", "mini", "studio", "vps"].map(Known);
        press(&mut app, KeyCode::Char('M'));
        // The name that it has is none of them, but can still be taken away.
        assert_eq!(picker(&app).choices(), [&all[..], &[Nobody]].concat());
        assert_eq!(picker(&app).selected, 0);

        for (text, choices) in [("i", &[all[0], all[1], all[2]][..]), ("old", &[])] {
            write(&mut app, text);
            assert_eq!(picker(&app).choices(), choices, "{text}");
            assert_eq!(picker(&app).is_refused(), choices.is_empty(), "{text}");
            if choices.is_empty() {
                press(&mut app, KeyCode::Enter);
                assert_eq!(app.view.active_modal(), Some(Modal::Machines));
            }
            app.handle_key(KeyCode::Char('u'), KeyModifiers::CONTROL);
        }
        assert_eq!(machines(&app), named(&["old", ""]));

        write(&mut app, "stu");
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.view.status, "S-1 is assigned to studio");
        assert_eq!(machines(&app), named(&["studio", ""]));

        // Somebody ends the connection on the command line.
        app.store.forget_hub().expect("disconnect");
        app.reload();
        assert_eq!(app.view.hub, None);
        press(&mut app, KeyCode::Char('M'));
        write(&mut app, "new");
        assert_eq!(chosen(&app), Some(MachineChoice::New("new")));
    }

    /// The human has excluded `vps` in the settings.
    #[test]
    fn an_excluded_machine_gets_no_items() {
        let mut app = board(&[None, Some("vps")]);
        connect_to_sample_hub(&mut app.store);
        app.config = toml::from_str("[machines.vps]\nassign = false\n").expect("config");
        let english =
            "assign: vps gets no new items: `[machines.vps] assign = false` in config.toml";
        let chinese = "分配：不给 vps 分配新的工作项：配置里写了 `[machines.vps] assign = false`";
        for (is_chinese, text) in [(false, english), (true, chinese)] {
            press(&mut app, KeyCode::Char('M'));
            write(&mut app, "vps");
            if is_chinese {
                ui::in_chinese(|| press(&mut app, KeyCode::Enter));
            } else {
                press(&mut app, KeyCode::Enter);
            }
            assert!(app.view.status_is_error);
            assert_eq!(app.view.status, text);
            assert_eq!(machines(&app), named(&["", "vps"]));
        }
        // The one that it has can go elsewhere.
        app.select_item("S-2");
        press(&mut app, KeyCode::Char('M'));
        write(&mut app, "air");
        press(&mut app, KeyCode::Enter);
        assert_eq!(machines(&app), named(&["", "air"]));
    }

    /// Nobody has said how hard S-1 is, and the human wants easy items only on `vps`.
    #[test]
    fn a_machine_does_not_get_an_item_that_is_too_hard_for_it() {
        let mut app = board(&[None]);
        connect_to_sample_hub(&mut app.store);
        let settings = "[machines.vps]\nmax_difficulty = \"easy\"\n";
        app.config = toml::from_str(settings).expect("config");
        let assign = |app: &mut App| {
            press(app, KeyCode::Char('M'));
            write(app, "vps");
            press(app, KeyCode::Enter);
            app.view.status.to_string()
        };
        assert_eq!(
            assign(&mut app),
            "assign: S-1 is medium by default, and vps only takes items up to easy: \
             `[machines.vps] max_difficulty = \"easy\"` in config.toml; change the difficulty of \
             the item or this setting, or choose another machine"
        );
        assert!(app.view.status_is_error);
        assert_eq!(
            ui::in_chinese(|| assign(&mut app)),
            "分配：S-1 的难度是中等（没有标明），超过了 vps 的难度上限（简单）：配置里写了 \
             `[machines.vps] max_difficulty = \"easy\"`；可以改工作项的难度或这项设置，也可以换一台机器"
        );
        assert_eq!(machines(&app), named(&[""]));
    }

    /// The name is registered no more by the time that Enter is pressed.
    #[test]
    fn a_machine_that_was_revoked_meanwhile_is_refused() {
        let mut app = board(&[None]);
        for (is_chinese, text) in [
            (
                false,
                "assign: no machine named studio is registered with the hub; there are: air, mini",
            ),
            (
                true,
                "分配：同步服务上没有登记名为 studio 的机器；已登记的有：air, mini",
            ),
        ] {
            connect_to_sample_hub(&mut app.store);
            press(&mut app, KeyCode::Char('M'));
            write(&mut app, "studio");
            let mut link = app.store.hub().expect("hub").expect("a connection");
            link.machines.truncate(2);
            app.store
                .record_hub_contact(&link.machine_id, &link.name, true, &link.machines)
                .expect("record");
            if is_chinese {
                ui::in_chinese(|| press(&mut app, KeyCode::Enter));
            } else {
                press(&mut app, KeyCode::Enter);
            }
            assert_eq!(app.view.status, text);
            assert_eq!(machines(&app), named(&[""]));
        }
    }

    /// The Live Connection writes what it hears into the database, next to the open board.
    #[test]
    fn a_card_changes_as_soon_as_its_machine_is_back_or_gone() {
        let dir = tempfile::tempdir().expect("dir");
        herdr_running(dir.path(), r#"echo '{"result":{"agents":[]}}'"#);
        let path = dir.path().join("scrum.db");
        let mut store = Store::open(&path).expect("store");
        let board = store.get_or_create_board("demo", "Demo", None).unwrap();
        let now = Timestamp::now();
        let mut link = HubLink::sample(now);
        let studio = &mut link.machines[2];
        studio.absence = Some(Absence {
            since: studio.last_seen_at.expect("a time"),
            noticed_at: now - SignedDuration::from_mins(3),
            back_since: None,
        });
        store
            .connect_hub(
                &link.machine_id,
                &link.name,
                link.can_invite,
                &link.machines,
            )
            .expect("connect");
        let mut new = sample_new_item("work");
        new.machine = Some("studio".to_string());
        store.create_item(board.id, &new, None).expect("item");
        for status in [Status::Ready, Status::InProgress] {
            store.move_item(board.id, "S-1", status).expect("move");
        }

        let mut app = App::for_board(Store::open(&path).expect("store"), board, Config::default());
        app.reload();
        app.view.now = Timestamp::now();
        assert!(shown(&app).contains("▣ studio · offline 12m"));
        for (minutes, card) in [(0, None), (40, Some("▣ studio · offline 40m"))] {
            let mut link = store.hub().expect("hub").expect("a connection");
            let studio = &mut link.machines[2];
            studio.online = minutes == 0;
            studio.last_seen_at = Some(Timestamp::now() - SignedDuration::from_mins(minutes));
            store
                .record_hub_contact(&link.machine_id, &link.name, true, &link.machines)
                .expect("record");
            assert!(app.reload_if_changed());
            app.view.now = Timestamp::now();
            let screen = shown(&app);
            assert!(screen.contains("▣ studio"), "{screen}");
            assert_eq!(screen.contains("offline"), card.is_some(), "{screen}");
            assert!(card.is_none_or(|card| screen.contains(card)), "{screen}");
            let line = "studio offline 40m: S-1";
            assert_eq!(screen.contains(line), card.is_some(), "{screen}");
        }
        assert!(app.view.turns().next().is_none());
    }

    #[test]
    fn what_cannot_be_changed_is_not_assigned() {
        let mut app = test_app();
        press(&mut app, KeyCode::Char('M'));
        assert_eq!(app.view.status, "no item selected");

        let mut app = board(&[None, None]);
        app.store
            .archive_item(app.board.id, "S-1")
            .expect("archive");
        app.view.show_archived = true;
        app.reload();
        app.select_item("S-1");
        press(&mut app, KeyCode::Char('M'));
        assert!(app.view.machine_picker.is_none());
        assert!(app.view.status.contains("S-1 is archived"));

        // An earlier sprint is only there to look at.
        app.store
            .start_sprint(app.board.id, "s1", 7, None)
            .expect("sprint");
        app.store
            .set_item_sprint(app.board.id, "S-2", Some(1))
            .expect("plan");
        for status in [
            Status::Ready,
            Status::InProgress,
            Status::Review,
            Status::Done,
        ] {
            app.store
                .move_item(app.board.id, "S-2", status)
                .expect("move");
        }
        app.store.close_sprint(app.board.id).expect("close");
        app.view.sprint_view = SprintView::Sprint(1);
        app.reload();
        app.select_item("S-2");
        press(&mut app, KeyCode::Char('M'));
        assert!(app.view.machine_picker.is_none());
        assert!(app.view.status.contains("read-only"));
    }

    #[test]
    fn the_filter_finds_the_items_of_a_machine() {
        let mut app = board(&[Some("mini"), Some("air"), None]);
        app.view.filter = "MIN".to_string();
        let items = app.view.items.iter();
        let mut found: Vec<&str> = items
            .filter(|item| app.view.matches_filter(item))
            .map(|item| item.key.as_str())
            .collect();
        found.sort_unstable();
        assert_eq!(found, ["S-1"]);

        // The alias finds it as well, and the real name still does.
        app.config = toml::from_str("[machines.mini]\nalias = \"M6 主机\"\n").expect("config");
        app.reload();
        for query in ["M6", "主机", "MIN"] {
            app.view.filter = query.to_string();
            let found: Vec<&str> = app
                .view
                .items
                .iter()
                .filter(|item| app.view.matches_filter(item))
                .map(|item| item.key.as_str())
                .collect();
            assert_eq!(found, ["S-1"], "{query}");
        }
        app.view.filter = "air 主机".to_string();
        assert!(!app.view.matches_filter(&app.view.items[0]));
    }

    #[test]
    fn the_swimlanes_are_grouped_by_machine_only_if_there_is_one() {
        use crate::tui::app::SwimlaneGroup::{Agent, Kind, Label, Machine};

        for (machines, groups) in [
            (&[None, None][..], &[Kind, Label, Agent, Kind][..]),
            (&[None, Some("mini")], &[Kind, Label, Agent, Machine, Kind]),
        ] {
            let mut app = board(machines);
            press(&mut app, KeyCode::Char('W'));
            for group in groups {
                let lane = app.view.swimlane.as_ref().expect("swimlanes");
                assert_eq!(lane.group_by, *group, "{machines:?}");
                press(&mut app, KeyCode::Char('g'));
            }
        }
    }
}
