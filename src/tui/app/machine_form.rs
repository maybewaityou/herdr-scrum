//! The form for how a Machine is shown on the board: its alias and its colour. What it saves goes
//! into the settings of this computer, see [`service::machine_look`](crate::service::machine_look).

use crossterm::event::{KeyCode, KeyModifiers};

use super::App;
use super::forms::{Dropdown, DropdownTarget};
use super::input::Input;
use super::{FormField, Modal};
use crate::domain::{ColorName, MachineColor};
use crate::service::machine_look::{Change, LookChange, LookRefusal, change_look};
use crate::tui::ui::{StatusText, status_text, tr};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MachineField {
    Alias,
    Color,
    Save,
    Cancel,
}

#[derive(Debug, Clone)]
pub struct MachineForm {
    /// The name of the Machine.
    pub machine: String,
    /// Empty if the board shows the name.
    pub alias: String,
    /// The name of a colour, or `#rrggbb` as far as it is written. Empty if the board gives the
    /// Machine one by itself.
    pub color: String,
    pub field: MachineField,
    opened_with: [String; 2],
}

impl MachineForm {
    pub fn new(machine: &str, alias: Option<&str>, color: Option<MachineColor>) -> Self {
        let alias = alias.unwrap_or_default().to_string();
        let color = color.map(|color| color.to_string()).unwrap_or_default();
        Self {
            machine: machine.to_string(),
            opened_with: [alias.clone(), color.clone()],
            alias,
            color,
            field: MachineField::Alias,
        }
    }

    pub(super) fn is_changed(&self) -> bool {
        [&self.alias, &self.color] != self.opened_with.each_ref()
    }

    /// Whether the human writes the colour as a number, and does not choose a name.
    pub fn is_number(&self) -> bool {
        self.color.starts_with('#')
    }

    /// The colour that the form has now. `None` if the board gives the Machine one, or if the
    /// number is not whole yet.
    pub fn chosen_color(&self) -> Option<MachineColor> {
        self.color.parse().ok()
    }

    /// What the human has changed. The rest stays as the settings have it by now.
    fn change(&self) -> LookChange {
        let [alias, color] = &self.opened_with;
        let change = |now: &String, before: &String| match now.trim() {
            _ if now == before => Change::Keep,
            "" => Change::Clear,
            text => Change::Set(text.to_string()),
        };
        LookChange {
            alias: change(&self.alias, alias),
            color: change(&self.color, color),
        }
    }

    fn next_field(&mut self) {
        self.field = match self.field {
            MachineField::Alias => MachineField::Color,
            MachineField::Color => MachineField::Save,
            MachineField::Save => MachineField::Cancel,
            MachineField::Cancel => MachineField::Alias,
        };
    }

    fn prev_field(&mut self) {
        self.field = match self.field {
            MachineField::Alias => MachineField::Cancel,
            MachineField::Color => MachineField::Alias,
            MachineField::Save => MachineField::Color,
            MachineField::Cancel => MachineField::Save,
        };
    }

    /// The input that has the keyboard.
    pub(super) fn input(&mut self) -> Option<Input<'_>> {
        match self.field {
            MachineField::Alias => Some(Input::line(&mut self.alias)),
            MachineField::Color => Some(Input::color(&mut self.color)),
            MachineField::Save | MachineField::Cancel => None,
        }
    }

    /// All colours to choose from: first the one that the board gives to the Machine, then those
    /// with a name, and last a number.
    pub fn color_list(&self) -> Dropdown {
        let named = ColorName::ALL.map(ColorName::as_str);
        let number = if self.is_number() && self.chosen_color().is_some() {
            &self.color
        } else {
            "#rrggbb"
        };
        let options = [tr("automatic")].into_iter().chain(named).chain([number]);
        let options: Vec<String> = options.map(str::to_string).collect();
        let current = if self.is_number() {
            options.len() - 1
        } else {
            let name = named.iter().position(|name| *name == self.color);
            name.map_or(0, |row| row + 1)
        };
        Dropdown {
            target: DropdownTarget::MachineColor,
            title: "Colour",
            options,
            selected: current,
            current,
        }
    }

    /// Take the colour in this row of the [list](Self::color_list).
    pub(super) fn choose_color(&mut self, row: usize) {
        let named = row.checked_sub(1).map(|row| ColorName::ALL.get(row));
        match named {
            None => self.color.clear(),
            Some(Some(name)) => self.color = name.as_str().to_string(),
            // The digits are typed next.
            Some(None) if !self.is_number() => self.color = "#".to_string(),
            Some(None) => {}
        }
    }
}

/// The key for it in the list of the Machines. It is no letter alone, because those go into the
/// filter of the list.
pub(super) fn is_look_key(code: KeyCode, modifiers: KeyModifiers) -> bool {
    matches!(code, KeyCode::Char('e' | 'E')) && modifiers.contains(KeyModifiers::CONTROL)
}

impl App {
    /// Open the form for the Machine `name`. What it was opened from stays below it.
    pub(super) fn open_machine_form(&mut self, name: &str) {
        let color = self.view.machine_colors.get(name).copied();
        let form = MachineForm::new(name, self.view.machine_alias(name), color);
        self.view.machine_form = Some(form);
        self.view.clear_form_problem(Modal::MachineForm);
    }

    pub(super) fn key_machine_form(&mut self, code: KeyCode) {
        let Some(form) = &mut self.view.machine_form else {
            return;
        };
        let is_color = form.field == MachineField::Color;
        match code {
            KeyCode::Esc => self.close_machine_form(),
            KeyCode::Enter => match form.field {
                MachineField::Alias => form.next_field(),
                MachineField::Color => self.view.dropdown = Some(form.color_list()),
                MachineField::Save => self.save_machine_form(),
                MachineField::Cancel => self.close_machine_form(),
            },
            KeyCode::Char(' ') if is_color => self.view.dropdown = Some(form.color_list()),
            KeyCode::Tab | KeyCode::Down => form.next_field(),
            KeyCode::BackTab | KeyCode::Up => form.prev_field(),
            KeyCode::Backspace => {
                if let Some(mut input) = form.input() {
                    input.pop();
                }
            }
            KeyCode::Char(character) => {
                if let Some(mut input) = form.input() {
                    input.push(character);
                }
            }
            _ => {}
        }
    }

    fn close_machine_form(&mut self) {
        if let Some(form) = self.view.machine_form.take() {
            self.view.clear_form_problem(Modal::MachineForm);
            self.view
                .info(status_text!("{} looks as before", form.machine));
        }
    }

    /// Write what has changed into the settings, and show it at once. If that is refused, the form
    /// stays open and says why.
    fn save_machine_form(&mut self) {
        self.view.clear_form_problem(Modal::MachineForm);
        let Some(form) = &self.view.machine_form else {
            return;
        };
        if !form.is_changed() {
            self.close_machine_form();
            return;
        }
        // Only a test has no settings.
        let Some(path) = &self.config_path else {
            return;
        };
        let (name, change) = (form.machine.clone(), form.change());
        let (local, board) = (self.local(), self.own_board());
        if let Err(error) = change_look(local, Some(board), path, &name, &change) {
            let field = match error.downcast_ref::<LookRefusal>() {
                Some(LookRefusal::Alias(_)) => Some(MachineField::Alias),
                Some(LookRefusal::Color(_)) => Some(MachineField::Color),
                _ => None,
            };
            let problem = StatusText::verbatim(self.explain(&error));
            self.form_failed(Modal::MachineForm, problem, field.map(FormField::Machine));
            return;
        }
        self.view.machine_form = None;
        self.view.clear_form_problem(Modal::MachineForm);
        // What is wrong with them was said before they were written.
        let _ = self.reload_config();
        if let Some(picker) = &mut self.view.machine_picker {
            picker.settings = self.config.machines.clone();
            picker.show(&name);
        }
        self.reload_requested = true;
        self.view
            .info(status_text!("saved the alias and the colour of {}", name));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::fs;
    use std::time::{Duration, Instant};

    use ratatui::layout::Rect;

    use crate::store::connect_to_sample_hub;
    use crate::tui::app::targets::{FormField, Target};
    use crate::tui::app::test_support::*;
    use crate::tui::app::view::Modal;

    const BEFORE: &str = "# mine\n[machines.air]  # upstairs\npriority = 2\n\n[ui]\nmouse = true\n";

    /// A board whose hub knows `air`, `mini` and others, with its own config file, and the finger
    /// of somebody without a keyboard.
    struct Desk {
        app: App,
        dir: tempfile::TempDir,
        now: Instant,
    }

    impl Desk {
        fn new(config: &str) -> Self {
            let mut app = test_app();
            connect_to_sample_hub(&mut app.store);
            let item = sample_new_item("work");
            app.store
                .create_item(app.board.id, &item, None)
                .expect("item");
            let dir = tempfile::tempdir().expect("tempdir");
            let path = dir.path().join("config.toml");
            fs::write(&path, config).expect("write");
            app.config_path = Some(path);
            app.reload();
            app.select_item("S-1");
            let now = Instant::now();
            Self { app, dir, now }
        }

        fn config(&self) -> String {
            fs::read_to_string(self.dir.path().join("config.toml")).expect("read")
        }

        fn press(&mut self, code: KeyCode, modifiers: KeyModifiers) {
            self.app.handle_key(code, modifiers);
        }

        fn write(&mut self, text: &str) {
            for character in text.chars() {
                self.press(KeyCode::Char(character), KeyModifiers::NONE);
            }
        }

        /// Touch the middle of what is at `target`, `times` in a row.
        fn tap(&mut self, target: Target, times: u32) {
            let screen = shown(&self.app);
            let Rect { width, height, .. } = SCREEN;
            let cells: Vec<(u16, u16)> = {
                let targets = self.app.view.targets.borrow();
                let all = (0..height).flat_map(|y| (0..width).map(move |x| (x, y)));
                all.filter(|(x, y)| targets.at(*x, *y) == Some(target))
                    .collect()
            };
            assert!(!cells.is_empty(), "no {target:?}:\n{screen}");
            let at = cells[cells.len() / 2];
            self.now += Duration::from_secs(1);
            for _ in 0..times {
                self.now += Duration::from_millis(200);
                click_on(&mut self.app, SCREEN, at, self.now);
            }
        }

        fn form(&self) -> &MachineForm {
            self.app.view.machine_form.as_ref().expect("the form")
        }

        fn problem(&self) -> Option<String> {
            self.app
                .view
                .form_problem_text(Modal::MachineForm)
                .map(|text| text.to_string())
        }

        fn modal(&self) -> Option<Modal> {
            self.app.view.active_modal()
        }

        /// Open the form for `air`, the first in the list.
        fn open(&mut self) {
            self.press(KeyCode::Char('M'), KeyModifiers::NONE);
            self.press(KeyCode::Char('e'), KeyModifiers::CONTROL);
            assert_eq!(self.form().machine, "air");
        }

        fn save(&mut self) {
            self.tap(field(MachineField::Save), 2);
        }
    }

    const fn field(field: MachineField) -> Target {
        Target::Field(FormField::Machine(field))
    }

    const MACHINES: Target = Target::Key(KeyCode::Char('M'), KeyModifiers::NONE);
    const LOOK: Target = Target::Key(KeyCode::Char('e'), KeyModifiers::CONTROL);
    const CLOSE: Target = Target::Key(KeyCode::Esc, KeyModifiers::NONE);

    #[test]
    fn a_finger_is_enough_to_choose_a_color_and_to_take_it_back() {
        let mut desk = Desk::new(BEFORE);
        for (row, line, look) in [
            (4, "color = \"violet\"\n", Some("violet")),
            (1, "color = \"cyan\"\n", Some("cyan")),
            (0, "", None),
        ] {
            desk.tap(MACHINES, 1);
            assert_eq!(desk.modal(), Some(Modal::Machines));
            // `air` is the first one, and who taps twice here means it once.
            desk.tap(LOOK, 2);
            assert_eq!(desk.modal(), Some(Modal::MachineForm));
            desk.tap(field(MachineField::Color), 2);
            assert_eq!(desk.modal(), Some(Modal::Dropdown));
            desk.tap(Target::Entry(row), 2);
            assert_eq!(desk.form().color, look.unwrap_or_default());
            desk.save();

            // The list shows it at once, with the same Machine selected.
            assert_eq!(desk.modal(), Some(Modal::Machines));
            let picker = desk.app.view.machine_picker.as_ref().expect("the list");
            assert_eq!(picker.known(), Some("air"));
            let color = desk.app.view.machine_colors.get("air");
            assert_eq!(color.map(ToString::to_string).as_deref(), look);
            let status = "saved the alias and the colour of air";
            assert_eq!(desk.app.view.status, status);
            let expected = BEFORE.replace("priority = 2\n", &format!("priority = 2\n{line}"));
            assert_eq!(desk.config(), expected);
            desk.tap(CLOSE, 1);
            assert_eq!(desk.modal(), None);
        }
    }

    #[test]
    fn an_alias_and_a_number_are_written_and_taken_back_with_the_keys() {
        let mut desk = Desk::new(BEFORE);
        desk.open();
        desk.write("Mac M6 ");
        desk.press(KeyCode::Enter, KeyModifiers::NONE);
        // Letters are no number, and only six digits fit.
        desk.write("blue#A98bfbff");
        assert_eq!(desk.form().color, "#A98bfb");
        desk.press(KeyCode::Tab, KeyModifiers::NONE);
        desk.press(KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(desk.app.view.display_name("air"), "Mac M6");
        assert!(shown(&desk.app).contains("Mac M6 (air)"));
        let set = "priority = 2\nalias = \"Mac M6\"\ncolor = \"#a98bfb\"\n";
        assert_eq!(desk.config(), BEFORE.replace("priority = 2\n", set));

        // The alias is found in the list, and leads back to all Machines.
        desk.write("m6");
        desk.press(KeyCode::Char('e'), KeyModifiers::CONTROL);
        assert_eq!(desk.form().alias, "Mac M6");
        desk.write("12345");
        (0.."Mac M612345".len()).for_each(|_| desk.press(KeyCode::Backspace, KeyModifiers::NONE));
        desk.press(KeyCode::Tab, KeyModifiers::NONE);
        (0.."#a98bfb".len()).for_each(|_| desk.press(KeyCode::Backspace, KeyModifiers::NONE));
        desk.save();
        assert_eq!(desk.app.view.display_name("air"), "air");
        assert_eq!(desk.config(), BEFORE);
        let picker = desk.app.view.machine_picker.as_ref().expect("the list");
        assert_eq!(picker.input, "");
    }

    #[test]
    fn a_number_goes_on_from_the_list_of_colors() {
        let mut form = MachineForm::new("air", None, None);
        let last = form.color_list().options.len() - 1;
        assert_eq!(form.color_list().options[last], "#rrggbb");
        form.choose_color(last);
        assert_eq!(form.color, "#");
        assert_eq!(form.chosen_color(), None);
        form.color = "#a98bfb".to_string();
        let list = form.color_list();
        assert_eq!((list.current, &list.options[last][..]), (last, "#a98bfb"));
        // Choosing it again leaves it.
        form.choose_color(last);
        assert_eq!(form.color, "#a98bfb");

        // There is one row for each colour that the settings know, and no other.
        for (row, name) in ColorName::ALL.into_iter().enumerate() {
            form.choose_color(row + 1);
            assert_eq!(form.chosen_color(), Some(MachineColor::Named(name)));
            assert_eq!(form.color_list().current, row + 1);
        }
        assert_eq!(last, ColorName::ALL.len() + 1);
        form.field = MachineField::Color;
        form.input().expect("its input").pop();
        assert_eq!(form.color, "");
    }

    #[test]
    fn what_is_wrong_stays_in_the_form_with_the_reason_and_is_not_written() {
        let config = format!("{BEFORE}\n[machines.mini]\nalias = \"M4\"\n");
        let mut desk = Desk::new(&config);
        desk.open();
        for (alias, color, why) in [
            ("M4", "", "M4 is already the alias of mini"),
            ("vps", "", "vps is the name of another machine"),
            (
                "a name that is much too long",
                "",
                "the alias is 28 columns wide; there is room for 20",
            ),
            (
                "",
                "#a9",
                "#a9 is no colour; a number needs six digits, such as #208090",
            ),
        ] {
            let form = desk.app.view.machine_form.as_mut().expect("the form");
            (form.alias, form.color) = (alias.to_string(), color.to_string());
            desk.save();
            assert_eq!(desk.problem().as_deref(), Some(why));
            assert!(
                shown(&desk.app).contains(&why[..40.min(why.len())]),
                "{why}"
            );
            assert_eq!(desk.config(), config);
            // It is read by then.
            desk.press(KeyCode::Backspace, KeyModifiers::NONE);
            assert!(desk.problem().is_none());
        }

        // Somebody has broken the file since.
        let broken = "[machines.air]\nalais = \"M6\"\n";
        fs::write(desk.dir.path().join("config.toml"), broken).expect("write");
        let form = desk.app.view.machine_form.as_mut().expect("the form");
        (form.alias, form.color) = ("M6".to_string(), String::new());
        desk.save();
        let problem = desk.problem().expect("a problem");
        let begins = "nothing was written, because config.toml has a mistake already, in line 2: ";
        assert!(problem.starts_with(begins), "{problem}");
        assert_eq!(desk.config(), broken);
    }

    #[test]
    fn what_others_have_changed_meanwhile_stays() {
        let mut desk = Desk::new("");
        desk.open();
        let theirs = "[machines.air]\nalias = \"upstairs\"\n";
        fs::write(desk.dir.path().join("config.toml"), theirs).expect("write");
        desk.app.view.machine_form.as_mut().expect("the form").color = "sky".to_string();
        desk.save();
        assert_eq!(desk.config(), format!("{theirs}color = \"sky\"\n"));
        assert_eq!(desk.app.view.display_name("air"), "upstairs");
    }

    #[test]
    fn an_error_about_the_alias_or_the_colour_takes_the_keys_and_goes_with_the_change() {
        let config = format!("{BEFORE}\n[machines.mini]\nalias = \"M4\"\n");
        let mut desk = Desk::new(&config);
        desk.open();
        desk.app.view.machine_form.as_mut().expect("the form").alias = "M4".to_string();
        desk.save();
        assert_eq!(desk.form().field, MachineField::Alias);
        assert_eq!(
            desk.problem().as_deref(),
            Some("M4 is already the alias of mini")
        );
        desk.press(KeyCode::Backspace, KeyModifiers::NONE);
        assert!(desk.problem().is_none(), "the reason goes with the change");

        // The colour's own reason puts the keys on the colour.
        let form = desk.app.view.machine_form.as_mut().expect("the form");
        form.alias.clear();
        form.color = "#a9".to_string();
        desk.save();
        assert_eq!(desk.form().field, MachineField::Color);
        assert!(
            desk.problem()
                .is_some_and(|problem| problem.contains("#a9 is no colour")),
            "{:?}",
            desk.problem()
        );
        desk.press(KeyCode::Backspace, KeyModifiers::NONE);
        assert!(desk.problem().is_none());
    }

    #[test]
    fn leaving_the_form_changes_nothing() {
        let mut desk = Desk::new(BEFORE);
        desk.open();
        desk.write("M6");
        // Two taps on the button are no mistake, unlike one Esc.
        desk.tap(field(MachineField::Cancel), 2);
        assert_eq!(desk.modal(), Some(Modal::Machines));
        assert_eq!(desk.app.view.status, "air looks as before");
        // Neither does saving what is as before.
        desk.press(KeyCode::Char('e'), KeyModifiers::CONTROL);
        desk.save();
        assert_eq!(desk.app.view.status, "air looks as before");
        assert_eq!(desk.config(), BEFORE);

        // One that nobody knows has no look.
        desk.write("nobody");
        desk.tap(LOOK, 1);
        assert_eq!(desk.modal(), Some(Modal::Machines));
        assert_eq!(desk.app.view.status, "choose a machine from the list first");
    }
}
