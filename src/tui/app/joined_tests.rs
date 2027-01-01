//! The board of another Machine on this screen: it is shown from its copy, and nothing that
//! the human or a reload does here changes anything.

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyModifiers};
use jiff::{SignedDuration, Timestamp};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::style::Color;

use super::targets::Target;
use super::test_support::*;
use super::view::{BoardColumn, Modal, SprintView};
use super::{App, KeyAction, Keymap, SwimlaneGroup};
use crate::config::Config;
use crate::domain::Incoming;
use crate::domain::dispatch::{NewDispatch, StartPayload};
use crate::domain::{Message, NewItem, ReviewVerdict, Status};
use crate::service::joined_boards::CopyTrouble;
use crate::service::joined_boards::tests::{Joining, facts};
use crate::service::live_connection::LiveState;
use crate::store::migrations::SCHEMA_VERSION;
use crate::store::{EntryVerdicts, NewReport, NewReview, ReorderTarget, Store};
use crate::test_dispatch::TestDispatch;
use crate::test_fake::write_fake;
use crate::tui::ui;

/// Every key that a terminal can send, more or less.
fn all_keys() -> Vec<(KeyCode, KeyModifiers)> {
    let characters = (' '..='~').map(KeyCode::Char);
    let special = [
        KeyCode::Enter,
        KeyCode::Esc,
        KeyCode::Tab,
        KeyCode::BackTab,
        KeyCode::Backspace,
        KeyCode::Delete,
        KeyCode::Up,
        KeyCode::Down,
        KeyCode::Left,
        KeyCode::Right,
        KeyCode::Home,
        KeyCode::End,
        KeyCode::PageUp,
        KeyCode::PageDown,
        KeyCode::F(5),
    ];
    let plain = characters.clone().chain(special);
    let plain = plain.map(|code| (code, KeyModifiers::NONE));
    let with = |modifier| ('a'..='z').map(move |it| (KeyCode::Char(it), modifier));
    let control = with(KeyModifiers::CONTROL).chain(with(KeyModifiers::ALT));
    plain.chain(control).collect()
}

/// A board on `mac` where every key would have something to do, and which this computer has
/// joined. Its sprint is over, and Herdr can be asked about its agents here as well.
struct Busy {
    both: Joining,
    dir: tempfile::TempDir,
}

impl Busy {
    fn new() -> Self {
        let mut both = Joining::new();
        let board = both.demo.id;
        let store = &mut both.mac.store;
        store.start_sprint(board, "s1", 5, None).expect("sprint");
        let sprint = store.current_sprint(board).expect("sprint").map(|it| it.id);
        for (title, path) in [
            ("later", &[][..]),
            ("next", &[Status::Ready]),
            ("now", &[Status::Ready, Status::InProgress]),
            ("read", &[Status::Ready, Status::InProgress, Status::Review]),
            (
                "over",
                &[
                    Status::Ready,
                    Status::InProgress,
                    Status::Review,
                    Status::Done,
                ],
            ),
        ] {
            let item = store.create_item(board, &sample_new_item(title), sprint);
            let key = item.expect("an item").key;
            for status in path {
                if *status == Status::InProgress {
                    let pane = format!("w1:{key}");
                    let started =
                        store.start_item_link(board, &key, "w1", &pane, Some("w1:t1"), "dev");
                    started.expect("start");
                } else {
                    store.move_item(board, &key, *status).expect("move");
                }
            }
            if title == "read" {
                let report = NewReport {
                    summary: "done",
                    follow_ups: &["a limit".to_string()],
                };
                store
                    .report_completion(board, &key, report, Some("w1:S-4"))
                    .expect("report");
            }
        }
        let path = both.mac.dir.path().join("scrum.db");
        let database = rusqlite::Connection::open(path).expect("open");
        database
            .execute_batch("UPDATE sprint SET starts_on = '2026-01-01', ends_on = '2026-01-05'")
            .expect("let the sprint be over");
        drop(database);
        both.check_in();
        let dir = tempfile::tempdir().expect("tempdir");
        let busy = Self { both, dir };
        busy.answer_as_herdr();
        busy
    }

    /// Herdr knows an agent in the pane of S-3 here, which waits for the human.
    fn answer_as_herdr(&self) {
        let list = serde_json::json!({ "result": { "agents": [{
            "agent": "claude", "name": "dev", "pane_id": "w1:S-3", "agent_status": "blocked",
        }]}});
        let log = self.dir.path().join("calls").display().to_string();
        herdr_running(
            self.dir.path(),
            &format!("echo \"$*\" >> '{log}'\necho '{list}'"),
        );
    }

    /// What Herdr was asked for or told, without its version.
    fn calls(&self) -> Vec<String> {
        let calls = fs::read_to_string(self.dir.path().join("calls")).unwrap_or_default();
        let calls = calls.lines().filter(|call| *call != "--version");
        calls.map(str::to_string).collect()
    }

    /// A config with which a board does all by itself that it can.
    fn config(&self) -> Config {
        let sent = self.dir.path().join("sent");
        let notifier = self.dir.path().join("notify.sh");
        let script = format!("#!/bin/sh\necho \"$2\" >> '{}'\n", sent.display());
        write_fake(&notifier, script);
        let mut config = Config::default();
        config.sprint.auto_close = true;
        config.notifications.enabled = true;
        config.notifications.command = Some(notifier.display().to_string());
        config
    }

    fn clone(&self) -> PathBuf {
        self.both.mini.dir.path().join("clone")
    }

    /// All that is in the clone but the repository itself.
    fn files(&self) -> Vec<String> {
        let files = fs::read_dir(self.clone()).expect("list");
        let names = files.map(|file| file.expect("a file").file_name());
        names.map(|it| it.to_string_lossy().into_owned()).collect()
    }
}

/// Open the board in the clone on `mini`, as the shortcut does.
pub(super) fn open_here(both: &Joining, config: Config) -> App {
    let path = both.mini.dir.path().join("scrum.db");
    let store = Store::open(&path).expect("open");
    let own = store.board_by_id(both.joined.board_id).expect("look up");
    let mut app = App::for_board(store, own.expect("the own board"), config);
    app.reload();
    app
}

fn press(app: &mut App, code: KeyCode) {
    app.handle_key(code, KeyModifiers::NONE);
}

fn titles(app: &App) -> Vec<&str> {
    let mut titles: Vec<&str> = app.view.items.iter().map(|it| &*it.title).collect();
    titles.sort_unstable();
    titles
}

/// Close everything, as if the board had just been opened.
fn back_to_the_board(app: &mut App) {
    app.view.filter_mode = false;
    for _ in 0..5 {
        if app.view.active_modal().is_none() {
            break;
        }
        press(app, KeyCode::Esc);
    }
    assert_eq!(app.view.active_modal(), None);
    app.view.clear_filter();
    app.view.marked.clear();
    app.view.collapse_columns();
    app.view.clear_status();
    (app.should_quit, app.reload_requested) = (false, false);
}

/// Everything that the board has said, in the status line and in the overlay on top.
fn said(app: &App) -> String {
    let view = &app.view;
    let messages = [
        view.standup.as_ref().and_then(|it| it.message.as_ref()),
        view.sprint_review
            .as_ref()
            .and_then(|it| it.message.as_ref()),
        view.retro.as_ref().and_then(|it| it.message.as_ref()),
        view.follow_up_list
            .as_ref()
            .and_then(|it| it.message.as_ref()),
    ];
    let messages = messages.into_iter().flatten().map(ToString::to_string);
    let status = view.status.to_string();
    messages.chain([status]).collect::<Vec<_>>().join("\n")
}

/// Panics if the last key has begun anything that changes the board, or a file.
fn assert_only_shown(app: &App, what: &str) {
    const OVERLAYS: [Modal; 12] = [
        Modal::Help,
        Modal::Burndown,
        Modal::Cfd,
        Modal::Flow,
        Modal::Swimlane,
        Modal::SprintReview,
        Modal::Retro,
        Modal::FollowUps,
        Modal::Standup,
        Modal::ItemDetail,
        Modal::SprintHistory,
        Modal::Boards,
    ];
    for modal in app.view.open_modals() {
        assert!(OVERLAYS.contains(&modal), "{what} opens {modal:?}");
    }
    let review = app.view.sprint_review.as_ref();
    assert!(review.is_none_or(|it| it.feedback_input.is_none() && it.existing.is_none()));
    let retro = app.view.retro.as_ref();
    assert!(
        retro.is_none_or(|it| !it.work.drafting && !it.work.changed && it.existing.is_none()),
        "{what}"
    );
    assert!(app.edit_requested.is_none(), "{what}");
    assert!(app.long_text_request.is_none(), "{what}");
    assert!(app.starting.is_empty() && app.view.pending.is_empty());
    // The copy refuses a write by itself, but nothing should come that far.
    let said = said(app);
    assert!(!said.contains("readonly"), "{what}: {said}");
    assert!(!said.contains("read-only database"), "{what}: {said}");
}

/// The settings are those of this computer, whose board it is does not matter.
#[test]
fn the_config_of_this_computer_can_be_edited_on_the_board_of_another_machine() {
    let busy = Busy::new();
    let mut app = open_here(&busy.both, Config::default());
    let path = busy.both.mini.dir.path().join("config.toml");
    app.config_path = Some(path.clone());
    press(&mut app, KeyCode::Char(','));
    assert_eq!(app.take_config_request(), Some(path.clone()));
    std::fs::write(&path, "[keys]\nhelp = \"K\"\n").expect("write config");
    app.config_edited(Ok(true));
    app.reload_if_changed();
    assert!(app.is_joined());
    assert_eq!(app.view.status, "config read again");
    press(&mut app, KeyCode::Char('K'));
    assert_eq!(app.view.active_modal(), Some(Modal::Help));
}

/// They are those of the Main Machine, and the settings here count for none of them.
#[test]
fn how_machines_are_shown_is_set_on_the_main_machine() {
    let busy = Busy::new();
    let mut app = open_here(&busy.both, Config::default());
    let path = busy.both.mini.dir.path().join("config.toml");
    let before = "# mine\n[ui]\nmouse = true\n";
    fs::write(&path, before).expect("write config");
    app.config_path = Some(path.clone());
    press(&mut app, KeyCode::Char('M'));
    assert_eq!(app.view.active_modal(), None);
    let refused = "items are assigned to machines, and aliases and colours are set, \
                   on the main machine mac";
    assert_eq!(app.view.status, refused);

    // Even if the form is open, because the board has been joined since.
    app.open_machine_form("mini");
    press(&mut app, KeyCode::Char('x'));
    for key in [KeyCode::Tab, KeyCode::Tab, KeyCode::Enter] {
        press(&mut app, key);
    }
    assert_eq!(
        app.view
            .form_problem_text(Modal::MachineForm)
            .map(|text| text.to_string())
            .as_deref(),
        Some(refused)
    );
    assert_eq!(fs::read_to_string(&path).expect("read"), before);
}

const REFUSED: [&str; 2] = ["main machine mac", "主机 mac 上"];

/// A new action does not compile until somebody has decided in [`KeyAction::only_shows`]
/// what it does here, and is pressed by this. So is every other key, in every overlay.
#[test]
fn no_key_changes_the_board_of_another_machine() {
    let mut busy = Busy::new();
    // Focus would send a request to the Main Machine, which this computer writes down.
    let hours = SignedDuration::from_hours(3);
    busy.both.hub.last_seen("mac", hours);
    busy.both.mini.check_in().expect("check in");
    let mut app = open_here(&busy.both, Config::default());
    assert_eq!(titles(&app), ["later", "next", "now", "over", "read"]);
    let files = busy.files();
    let local = Store::open(&busy.both.mini.dir.path().join("scrum.db")).expect("open");
    let version = local.data_version().expect("version");

    let keys: Vec<String> = app.view.items.iter().map(|it| it.key.clone()).collect();
    for key in &keys {
        for is_marked in [false, true] {
            for (_, action) in Keymap::configurable() {
                let what = format!("{action:?} on {key}, marked: {is_marked}");
                back_to_the_board(&mut app);
                app.select_item(key);
                if is_marked {
                    app.view.marked.insert(key.clone());
                }
                let code = KeyCode::Char(app.view.keymap.get(*action));
                press(&mut app, code);
                assert_only_shown(&app, &what);
                let said = app.view.status.to_string();
                let is_refused = app.view.status_is_error && said.contains(REFUSED[0]);
                // Focus only says where the agent is; it changes nothing.
                let is_focus = matches!(action, KeyAction::Focus);
                assert_eq!(
                    is_refused,
                    !action.only_shows() && !is_focus,
                    "{what}: {said}"
                );
                if !action.only_shows() && !is_focus {
                    assert_eq!(app.view.active_modal(), None, "{what}");
                    assert!(!app.reload_requested, "{what}");
                }
            }
            for (code, modifiers) in all_keys() {
                back_to_the_board(&mut app);
                app.select_item(key);
                if is_marked {
                    app.view.marked.insert(key.clone());
                }
                app.handle_key(code, modifiers);
                assert_only_shown(&app, &format!("{code:?} on {key}"));
            }
        }
    }
    back_to_the_board(&mut app);
    app.handle_key(KeyCode::Char('z'), KeyModifiers::CONTROL);
    assert!(said(&app).contains(REFUSED[0]), "{}", said(&app));

    let mut opened = Vec::new();
    let openers = Keymap::configurable().iter().map(|(_, action)| *action);
    let openers = openers.filter(|action| action.only_shows());
    let openers = openers.map(|action| KeyCode::Char(app.view.keymap.get(action)));
    let openers: Vec<KeyCode> = openers.chain([KeyCode::Enter]).collect();
    for opener in openers {
        back_to_the_board(&mut app);
        app.select_item("S-4");
        press(&mut app, opener);
        let Some(modal) = app.view.active_modal() else {
            continue;
        };
        opened.push(modal);
        for (code, modifiers) in all_keys() {
            if app.view.active_modal() != Some(modal) {
                back_to_the_board(&mut app);
                app.select_item("S-4");
                press(&mut app, opener);
            }
            assert_eq!(app.view.active_modal(), Some(modal));
            app.handle_key(code, modifiers);
            assert_only_shown(&app, &format!("{code:?} in {modal:?}"));
        }
    }
    assert_eq!(
        opened.len(),
        12,
        "every overlay that only shows: {opened:?}"
    );

    // In these, the refusal stands where the overlay says everything else.
    let refuses = [
        (KeyAction::Standup, "w"),
        (KeyAction::SprintReview, "aw"),
        (KeyAction::Retro, " dew"),
        (KeyAction::FollowUps, "nx"),
    ];
    for (action, keys) in refuses {
        for key in keys.chars() {
            let press = |app: &mut App| {
                back_to_the_board(app);
                press(app, KeyCode::Char(app.view.keymap.get(action)));
                press(app, KeyCode::Char(key));
                assert_eq!(app.view.status.to_string(), "", "{action:?} {key}");
                said(app)
            };
            let says = [press(&mut app), ui::in_chinese(|| press(&mut app))];
            for (says, expected) in says.iter().zip(REFUSED) {
                assert!(says.contains(expected), "{action:?} {key}: {says}");
            }
        }
    }

    assert_eq!(busy.calls(), [""; 0], "Herdr has nothing to do with it");
    assert_eq!(busy.files(), files);
    assert_eq!(local.data_version().expect("version"), version);
    assert!(app.view.joined.is_some());
}

#[test]
fn a_reload_does_nothing_for_the_board_of_another_machine() {
    let mut busy = Busy::new();
    let sent = busy.dir.path().join("sent");
    let mut app = open_here(&busy.both, busy.config());
    for _ in 0..3 {
        app.reload();
    }
    let sprint = app.view.sprint.as_ref().expect("it is still open");
    assert_eq!(sprint.name, "s1");
    let agent = app
        .view
        .items
        .iter()
        .find(|it| it.key == "S-3")
        .expect("S-3");
    assert_eq!(agent.status, Status::InProgress);
    assert!(
        app.view.agent_status.is_empty(),
        "the panes there are others"
    );
    let kind = app.view.agent_kinds.developers.get(&agent.id);
    assert_eq!(kind.map(String::as_str), Some("claude"));
    assert_eq!(app.view.event_prompt.as_ref().map(|it| it.event), None);
    assert_eq!(app.view.notice.to_string(), "");
    assert_eq!(busy.calls(), [""; 0]);
    assert!(!sent.exists());
    assert!(
        busy.both
            .mac
            .store
            .current_sprint(busy.both.demo.id)
            .unwrap()
            .is_some()
    );

    // The same board where it belongs, with the same config.
    let path = busy.both.mac.dir.path().join("scrum.db");
    let config = busy.config();
    let mut there = App::for_board(
        Store::open(&path).expect("open"),
        busy.both.demo.clone(),
        config,
    );
    there.reload();
    assert!(there.view.sprint.is_none(), "it was over");
    assert!(there.view.event_prompt.is_some());
    assert!(!busy.calls().is_empty());
    assert!(fs::read_to_string(&sent).expect("sent").contains("S-3"));

    // It is the Main Machine that has closed it, so that is where the human is asked.
    busy.both.demo = there.board.clone();
    busy.both.check_in();
    assert!(app.reload_if_changed());
    assert!(app.view.sprint.is_none());
    assert!(app.view.event_prompt.is_none());
}

/// Settings in which these Machines have these aliases.
fn with_aliases(aliases: &[(&str, &str)]) -> Config {
    let mut config = Config::default();
    for (name, alias) in aliases {
        let machine = config.machines.entry(name.to_string()).or_default();
        machine.alias = Some(alias.to_string());
    }
    config
}

/// The human sets them once, on the Main Machine.
#[test]
fn the_board_of_another_machine_has_the_aliases_from_there_and_none_from_here() {
    let mut both = Joining::new();
    let new = NewItem {
        machine: Some("mini".to_string()),
        ..sample_new_item("work")
    };
    let item = both.mac.store.create_item(both.demo.id, &new, None);
    let key = item.expect("an item").key;
    both.mac
        .store
        .move_item(both.demo.id, &key, Status::Ready)
        .expect("ready");
    let path = both.mac.dir.path().join("scrum.db");
    let database = rusqlite::Connection::open(path).expect("open");
    crate::test_dispatch::dispatched(&database, &key, "mini");
    drop(database);
    both.check_in_with(&with_aliases(&[("mac", "Big Mac"), ("mini", "Tiny")]));

    let mut here = with_aliases(&[("mac", "Own"), ("mini", "Mine"), ("air", "Mine too")]);
    here.wip_limits.machines = [("mini".to_string(), 0)].into();
    let mut app = open_here(&both, here);
    let is_shown = |app: &App, texts: &[&str]| {
        let shown = shown(app);
        for text in texts {
            assert!(shown.contains(text), "no {text:?} in {shown}");
        }
        assert!(!shown.contains("Own") && !shown.contains("Mine"), "{shown}");
    };
    // The header, the card, and the line above the columns.
    is_shown(&app, &["main machine Big Mac", "▣ Tiny", "Tiny 1/0"]);
    // The status line goes by the same aliases as the rest of the board.
    let dispatched = crate::store::StoreError::Dispatched {
        key: key.clone(),
        machine: "mini".to_string(),
    };
    let why = app.explain(&anyhow::Error::new(dispatched));
    app.view.error(ui::StatusText::verbatim(why));
    is_shown(&app, &["S-1 has been dispatched to Tiny"]);
    let message = Message::new("the answer came from {}", ["mini".to_string()]);
    assert!(
        app.message(&message).contains("Tiny"),
        "{}",
        app.message(&message)
    );
    let notice = crate::service::auto_review::Notice::Dispatched {
        key: key.clone(),
        machine: "mini".to_string(),
    };
    assert!(
        app.notice(&notice).contains("Tiny"),
        "{}",
        app.notice(&notice)
    );
    app.view.clear_status();
    app.select_item(&key);
    press(&mut app, KeyCode::Enter);
    is_shown(&app, &["Tiny (mini)"]);
    back_to_the_board(&mut app);
    press(&mut app, KeyCode::Char('W'));
    while app.view.swimlane.as_ref().expect("swimlanes").group_by != SwimlaneGroup::Machine {
        press(&mut app, KeyCode::Char('g'));
    }
    is_shown(&app, &["Tiny (1)"]);
    back_to_the_board(&mut app);
    press(&mut app, KeyCode::Char('n'));
    is_shown(&app, &["change it on its main machine Big Mac"]);
    press(&mut app, KeyCode::Char('o'));
    is_shown(&app, &["on Big Mac, as of"]);
    back_to_the_board(&mut app);

    // The window stays open while they change there, and while one of them goes.
    both.check_in_with(&with_aliases(&[("mac", "Big Mac"), ("mini", "Smol")]));
    assert!(app.reload_if_changed());
    is_shown(&app, &["main machine Big Mac", "▣ Smol"]);
    both.check_in_with(&with_aliases(&[("mini", "Smol")]));
    assert!(app.reload_if_changed());
    is_shown(&app, &["main machine mac", "▣ Smol"]);
    both.check_in();
    assert!(app.reload_if_changed());
    is_shown(&app, &["main machine mac", "▣ mini"]);
    both.check_in();
    assert!(!app.reload_if_changed(), "nothing is new");

    // Its own board has those from here again.
    let mut local = Store::open(&both.mini.dir.path().join("scrum.db")).expect("open");
    let clone = both.mini.dir.path().join("clone");
    let config = Config::default();
    crate::service::joined_boards::leave(&mut local, &both.joined, &config).expect("leave");
    let own = local.get_or_create_board("own", "own", Some(&clone));
    let mut app = App::for_board(
        local,
        own.expect("a board"),
        with_aliases(&[("mini", "Mine")]),
    );
    app.reload();
    assert_eq!(app.view.display_name("mini"), "Mine");
}

/// Settings in which these Machines have these colours.
fn with_colors(colors: &[(&str, &str)]) -> Config {
    let mut config = Config::default();
    for (name, color) in colors {
        let machine = config.machines.entry(name.to_string()).or_default();
        machine.color = Some(color.to_string());
    }
    config
}

/// The colour in which the board has `text` on the screen.
fn color_on_screen(app: &App, text: &str) -> Color {
    let mut terminal = Terminal::new(TestBackend::new(200, 50)).expect("terminal");
    let frame = terminal.draw(|frame| ui::draw(frame, &app.view));
    let buffer = frame.expect("draw").buffer;
    let found = buffer.content.iter().enumerate().find(|(start, _)| {
        let cells = buffer.content[*start..].iter().map(|cell| cell.symbol());
        cells.take(text.chars().count()).collect::<String>() == text
    });
    found.unwrap_or_else(|| panic!("no {text:?}")).1.fg
}

/// As with the aliases.
#[test]
fn the_board_of_another_machine_has_the_colors_from_there_and_none_from_here() {
    let mut both = Joining::new();
    let new = NewItem {
        machine: Some("mini".to_string()),
        ..sample_new_item("work")
    };
    let item = both.mac.store.create_item(both.demo.id, &new, None);
    let key = item.expect("an item").key;
    both.mac
        .store
        .move_item(both.demo.id, &key, Status::Ready)
        .expect("ready");
    both.check_in();
    let here = with_colors(&[("mac", "#010203"), ("mini", "#040506")]);
    let mut app = open_here(&both, here);
    let usual = color_on_screen(&app, "▣ mini");
    assert_ne!(usual, Color::Rgb(4, 5, 6), "not the one from here");

    // The window stays open while it is chosen there, and changed, and taken back.
    for (chosen, shown) in [
        (&[("mini", "#123456")][..], Color::Rgb(0x12, 0x34, 0x56)),
        (&[("mini", "#654321")], Color::Rgb(0x65, 0x43, 0x21)),
        (&[("mac", "#654321")], usual),
        (&[], usual),
    ] {
        let there = with_colors(chosen);
        both.check_in_with(&there);
        assert!(app.reload_if_changed(), "{chosen:?}");
        assert_eq!(color_on_screen(&app, "▣ mini"), shown, "{chosen:?}");
        both.check_in_with(&there);
        assert!(!app.reload_if_changed(), "no copy without a change");
    }

    // What the settings here would refuse, an older or a wrong program there may send.
    both.check_in_with(&with_colors(&[("mini", "red")]));
    assert!(app.reload_if_changed());
    assert_eq!(color_on_screen(&app, "▣ mini"), usual);
    assert_eq!(app.view.machine_colors, [].into());
}

#[test]
fn a_new_copy_leaves_the_selection_and_the_details_where_they_are() {
    let mut busy = Busy::new();
    let mut app = open_here(&busy.both, Config::default());
    app.select_item("S-3");
    app.view.show_sprint_view(SprintView::All);
    app.reload();
    app.select_item("S-3");
    press(&mut app, KeyCode::Enter);
    app.view.item_detail.as_ref().expect("open").scroll.set(4);
    let made_at = |app: &App| app.view.joined.as_ref().and_then(|it| it.made_at);
    let before = made_at(&app).expect("a copy");
    assert!(!app.reload_if_changed(), "nothing is new");

    let board = busy.both.demo.id;
    let store = &mut busy.both.mac.store;
    for title in ["new one", "new two"] {
        let new = sample_new_item(title);
        let key = store.create_item(board, &new, None).expect("item").key;
        for status in [Status::Ready, Status::InProgress] {
            store.move_item(board, &key, status).expect("move");
        }
        store
            .reorder_item(board, &key, ReorderTarget::Top)
            .expect("to the top");
    }
    busy.both.check_in();
    assert!(app.reload_if_changed());
    assert_eq!(titles(&app).len(), 7);
    assert!(made_at(&app).expect("a copy") > before);
    assert_eq!(app.view.selected_item().expect("selected").key, "S-3");
    assert_eq!(app.view.sprint_view, SprintView::All);
    let detail = app.view.item_detail.as_ref().expect("still open");
    assert_eq!((&*detail.item.key, detail.scroll.get()), ("S-3", 4));
    assert!(!app.reload_if_changed());
}

#[test]
fn the_board_goes_on_with_the_last_good_copy_and_says_what_is_wrong() {
    let mut busy = Busy::new();
    let mut app = open_here(&busy.both, Config::default());
    let shown = titles(&app).len();
    let good = busy.both.database();
    let soon = Timestamp::now() + Duration::from_secs(60);
    let facts = |schema| facts(soon, schema);
    let wrong_key = "cd".repeat(32);
    let key = busy.both.mac.key();
    for (key, schema, expected) in [
        (&wrong_key, SCHEMA_VERSION, CopyTrouble::WrongSignature),
        (
            &key,
            SCHEMA_VERSION + 1,
            CopyTrouble::Newer {
                program: "9.8.7".to_string(),
                schema: SCHEMA_VERSION + 1,
            },
        ),
    ] {
        busy.both.hand_over(&good, facts(schema), key);
        busy.both.mini.check_in().expect("check in");
        assert!(app.reload_if_changed());
        assert_eq!(titles(&app).len(), shown);
        let joined = app.view.joined.as_ref().expect("joined");
        assert_eq!(joined.trouble, Some(expected));
        assert!(joined.made_at.is_some());
        // Another window that is opened now is no worse off.
        assert_eq!(
            titles(&open_here(&busy.both, Config::default())).len(),
            shown
        );
    }
}

#[test]
fn a_window_follows_when_its_repository_joins_a_board_and_leaves_it() {
    let mut busy = Busy::new();
    let path = busy.both.mini.dir.path().join("scrum.db");
    let mut local = Store::open(&path).expect("open");
    crate::service::joined_boards::leave(&mut local, &busy.both.joined, &Config::default())
        .expect("leave");
    let own = local.get_or_create_board("mine", "Mine", Some(&busy.clone()));
    let own = own.expect("a board");
    let store = Store::open(&path).expect("open");
    let mut app = App::for_board(store, own.clone(), Config::default());
    app.reload();
    assert_eq!((app.view.joined.is_none(), titles(&app).len()), (true, 0));

    let config = Config::default();
    let join = |local: &mut Store| {
        crate::service::joined_boards::join(local, &busy.clone(), None, &config).expect("join")
    };
    let joined = join(&mut local);
    assert!(app.reload_if_changed());
    assert_eq!(app.view.active_modal(), None);
    let view = app.view.joined.as_ref().expect("joined");
    assert_eq!((view.made_at, view.live.state), (None, LiveState::Off));
    // The window says that it waits for the copy, so it comes.
    busy.both.joined = joined.joined.clone();
    busy.both.check_in();
    assert!(app.reload_if_changed());
    assert_eq!(
        (app.view.board_name.as_str(), titles(&app).len()),
        ("demo", 5)
    );
    assert!(app.own_board().is_same(&own));

    crate::service::joined_boards::leave(&mut local, &joined.joined, &Config::default())
        .expect("leave");
    assert!(app.reload_if_changed());
    assert!(app.view.joined.is_none());
    assert_eq!(
        (app.view.board_name.as_str(), titles(&app).len()),
        ("Mine", 0)
    );
    press(&mut app, KeyCode::Char('n'));
    assert_eq!(app.view.active_modal(), Some(Modal::NewItem));
}

#[test]
fn a_board_that_was_only_there_for_the_copy_is_gone_once_it_is_left() {
    let busy = Busy::new();
    let mut app = open_here(&busy.both, Config::default());
    let mut local = Store::open(&busy.both.mini.dir.path().join("scrum.db")).expect("open");
    crate::service::joined_boards::leave(&mut local, &busy.both.joined, &Config::default())
        .expect("leave");
    assert!(app.notice_deleted_boards());
    assert_eq!(app.view.active_modal(), Some(Modal::Deleted));
    assert!(app.view.was_joined);
    let shown = shown(&app);
    assert!(
        shown.contains("Board left") && !shown.contains("with all its items"),
        "{shown}"
    );
}

#[test]
fn the_list_of_boards_has_the_numbers_of_the_copy_and_goes_there_and_back() {
    let mut busy = Busy::new();
    let path = busy.both.mini.dir.path().join("scrum.db");
    let mut local = Store::open(&path).expect("open");
    let other = local
        .get_or_create_board("other", "Other", None)
        .expect("a board");
    let store = Store::open(&path).expect("open");
    let mut app = App::for_board(store, other, Config::default());
    app.reload();
    let numbers = |app: &App| {
        let demo = app.view.boards.iter().find(|board| board.label == "demo");
        let demo = demo.expect("listed");
        assert!(
            demo.overview
                .joined
                .as_ref()
                .expect("joined")
                .made_at
                .is_some()
        );
        (demo.overview.in_progress, demo.turns(), demo.is_open)
    };
    assert_eq!(numbers(&app), (1, 1, false));
    assert_eq!(app.view.turns_elsewhere(), 0, "that may be long done");

    let go = |app: &mut App, label: &str| {
        press(app, KeyCode::Char('o'));
        while app.view.selected_board().expect("a board").label != label {
            press(app, KeyCode::Char('j'));
        }
        press(app, KeyCode::Enter);
        assert_eq!(app.view.active_modal(), None);
        assert!(app.take_arrival());
        assert!(said(app).contains("switched to"), "{}", said(app));
    };
    go(&mut app, "demo");
    assert_eq!(titles(&app).len(), 5);
    assert_eq!(numbers(&app), (1, 1, true));
    assert_eq!(app.own_board().id, busy.both.joined.board_id);
    press(&mut app, KeyCode::Char('n'));
    assert!(said(&app).contains(REFUSED[0]));

    go(&mut app, "Other");
    assert!(app.view.joined.is_none());
    press(&mut app, KeyCode::Char('n'));
    assert_eq!(app.view.active_modal(), Some(Modal::NewItem));
    press(&mut app, KeyCode::Esc);

    // Only `busy` itself still has it open. The list follows all the same.
    let board = busy.both.demo.id;
    let store = &mut busy.both.mac.store;
    store
        .move_item(board, "S-2", Status::InProgress)
        .expect("move");
    busy.both.check_in();
    app.reload();
    assert_eq!(numbers(&app), (2, 1, false));
    go(&mut app, "demo");
    assert_eq!(numbers(&app), (2, 1, true));
    let started = app
        .view
        .items
        .iter()
        .find(|it| it.key == "S-2")
        .expect("S-2");
    assert_eq!(started.status, Status::InProgress);
}

#[test]
fn a_column_of_the_copy_expands_like_any_other() {
    let busy = Busy::new();
    let mut app = open_here(&busy.both, Config::default());
    app.select_item("S-3");
    press(&mut app, KeyCode::Char('z'));
    assert_eq!(
        app.view.expanded_column(),
        Some(BoardColumn::Status(Status::InProgress))
    );
    assert!(
        app.view
            .hidden_columns()
            .iter()
            .any(|(index, _)| *index == 5)
    );

    // The arrow keys move to the next column and expand it as well.
    press(&mut app, KeyCode::Left);
    assert_eq!(app.view.selected_col, 1);
    assert_eq!(
        app.view.expanded_column(),
        Some(BoardColumn::Status(Status::Ready))
    );

    // A double click on the title of a column expands it.
    let at = (20, 3);
    let now = Instant::now();
    click_on(&mut app, SCREEN, at, now);
    click_on(&mut app, SCREEN, at, now + Duration::from_millis(100));
    assert_eq!(
        app.view.expanded_column(),
        Some(BoardColumn::Status(Status::Backlog))
    );

    // Esc restores all columns before it quits.
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.view.expanded_column(), None);
    assert!(!app.should_quit);

    // So does one on a card, and then a click on another column expands that one.
    let at = cells_of(&app, Target::Card(2, 0), 70)[0];
    let now = now + Duration::from_secs(1);
    click_on(&mut app, SCREEN, at, now);
    click_on(&mut app, SCREEN, at, now + Duration::from_millis(100));
    assert_eq!(app.view.active_modal(), None);
    assert!(app.view.is_expanded(2));
    let key = app.view.selected_item().expect("a card").key.clone();

    // In the expanded column two clicks on the card open its details.
    let at = cells_of(&app, Target::Card(2, 0), 70)[0];
    let now = now + Duration::from_secs(1);
    click_on(&mut app, SCREEN, at, now);
    click_on(&mut app, SCREEN, at, now + Duration::from_millis(100));
    let opened = app.view.item_detail.as_ref().map(|it| it.item.key.clone());
    assert_eq!(opened.as_deref(), Some(key.as_str()));
    assert!(app.view.is_expanded(2));
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.view.active_modal(), None);
    assert!(app.view.is_expanded(2));
    assert_eq!(app.view.selected_item().expect("a card").key, key);

    // A click on another column while one is expanded expands that one.
    click_on(&mut app, SCREEN, (20, 20), now + Duration::from_secs(1));
    assert!(app.view.is_expanded(1));

    // Two clicks on its title restore all columns.
    let at = cells_of(&app, Target::Column(1), 70)[0];
    let now = now + Duration::from_secs(2);
    click_on(&mut app, SCREEN, at, now);
    click_on(&mut app, SCREEN, at, now + Duration::from_millis(100));
    assert_eq!(app.view.active_modal(), None);
    assert_eq!(app.view.expanded_column(), None);
    assert!(app.view.joined.is_some());
}

/// What an expanded card shows on the board of another Machine comes from its copy, and
/// what the copy does not have is left out.
#[test]
fn an_expanded_card_on_the_copy_shows_what_the_board_has_and_nothing_more() {
    let mut both = Joining::new();
    let board = both.demo.id;
    let store = &mut both.mac.store;
    let blocker = store
        .create_item(board, &sample_new_item("open blocker"), None)
        .expect("blocker");
    let described = store
        .create_item(
            board,
            &NewItem {
                description: Some("Read **me** first".to_string()),
                labels: vec!["ui".to_string()],
                ..sample_new_item("on the copy")
            },
            None,
        )
        .expect("item");
    store
        .move_item(board, &described.key, Status::Ready)
        .unwrap();
    store
        .add_dependency(board, &described.key, &blocker.key)
        .unwrap();
    let blocked = store
        .create_item(board, &sample_new_item("blocked on mac"), None)
        .expect("blocked");
    for status in [Status::Ready, Status::InProgress] {
        store.move_item(board, &blocked.key, status).unwrap();
    }
    store
        .block_item(board, &blocked.key, Some("waiting on call"), None)
        .unwrap();
    let reviewed = store
        .create_item(board, &sample_new_item("reviewed on mac"), None)
        .expect("reviewed");
    for status in [Status::Ready, Status::InProgress, Status::Review] {
        store.move_item(board, &reviewed.key, status).unwrap();
    }
    store
        .report_completion(board, &reviewed.key, "Report **text**", None)
        .unwrap();
    store
        .start_review(NewReview {
            board_id: board,
            key: &reviewed.key,
            reviewer_agent: "reviewer-on-mac",
            agent_kind: "claude",
            instead_of: None,
            reviewer_pane: None,
            reviewer_workspace: None,
            reviewer_tab: None,
            token: "token",
            base_ref: None,
            head_ref: None,
            commit: None,
            auto_review: None,
            settled: &[],
        })
        .unwrap();
    store
        .finish_review(
            board,
            &reviewed.key,
            ReviewVerdict::Rejected,
            Some("Missing **tests**"),
            "token",
            false,
            EntryVerdicts::default(),
        )
        .unwrap();
    let done = store
        .create_item(board, &sample_new_item("done on mac"), None)
        .expect("done");
    for status in [Status::Ready, Status::InProgress, Status::Review] {
        store.move_item(board, &done.key, status).unwrap();
    }
    store
        .report_completion(board, &done.key, "Shipped **it**", None)
        .unwrap();
    store.move_item(board, &done.key, Status::Done).unwrap();
    both.check_in();

    let mut app = open_here(&both, Config::default());
    assert!(app.is_joined());
    let more = |app: &App, key: &str| {
        let item = app.view.items.iter().find(|it| it.key == key).expect(key);
        app.view
            .card_more
            .get(&item.id)
            .cloned()
            .expect("card more")
    };
    let described_more = more(&app, &described.key);
    assert_eq!(described_more.description.as_deref(), Some("Read me first"));
    assert_eq!(described_more.labels.as_deref(), Some("ui"));
    assert_eq!(
        described_more.waits_for.as_deref(),
        Some(blocker.key.as_str())
    );
    let blocked_more = more(&app, &blocked.key);
    assert_eq!(
        blocked_more
            .blocked
            .as_ref()
            .map(|reason| reason.note.as_str()),
        Some("waiting on call")
    );
    let reviewed_more = more(&app, &reviewed.key);
    assert_eq!(reviewed_more.report.as_deref(), Some("Report text"));
    assert_eq!(reviewed_more.review.as_deref(), Some("Missing tests"));
    let done_more = more(&app, &done.key);
    assert_eq!(done_more.report.as_deref(), Some("Shipped it"));
    assert_eq!(done_more.review, None);
    assert_eq!(done_more.blocked, None);

    // The expanded cards of the copy say the same.
    app.select_item(&described.key);
    let column = app.view.selected_col;
    app.view.expand_column(column);
    let text = shown(&app);
    assert!(text.contains("description: Read me first"), "{text}");
    assert!(
        text.contains(&format!("waits for: {}", blocker.key)),
        "{text}"
    );
    app.view.collapse_columns();
    app.select_item(&blocked.key);
    app.view.expand_column(app.view.selected_col);
    let text = shown(&app);
    assert!(text.contains("blocked: waiting on call"), "{text}");
    app.view.collapse_columns();
    app.select_item(&reviewed.key);
    app.view.expand_column(app.view.selected_col);
    let text = shown(&app);
    assert!(text.contains("report: Report text"), "{text}");
    assert!(text.contains("review: Missing tests"), "{text}");

    // An item without any of it has no extra rows.
    app.view.collapse_columns();
    app.select_item(&blocker.key);
    app.view.expand_column(app.view.selected_col);
    let text = shown(&app);
    assert!(!text.contains("description:"), "{text}");
    assert!(!text.contains("labels:"), "{text}");
    assert!(!text.contains("waits for:"), "{text}");
}

/// The ids of the Main Machine's Herdr may exist here too. Focus asks that machine instead of
/// going to them.
#[test]
fn f_on_a_copy_asks_the_machine_that_the_agent_is_on() {
    let mut both = Joining::new();
    let board = both.demo.id;
    let item = both
        .mac
        .store
        .create_item(board, &sample_new_item("on mac"), None)
        .expect("item");
    let key = item.key.clone();
    both.mac
        .store
        .move_item(board, &key, Status::Ready)
        .expect("ready");
    both.mac
        .store
        .start_item_link(board, &key, "w1", "w1:p1", Some("w1:t1"), "mac-dev")
        .expect("start");
    both.check_in();
    let log = both.mini.dir.path().join("calls");
    let script = format!(
        "echo \"$*\" >> '{}'\necho '{{\"result\":{{\"agents\":[]}}}}'",
        log.display()
    );
    herdr_running(both.mini.dir.path(), &script);
    let mut app = open_here(&both, Config::default());
    app.select_item(&key);
    press(&mut app, KeyCode::Char('f'));
    let asking = format!("asking mac to show the agent of {key}…");
    assert_eq!(app.view.status.to_string(), asking);
    assert!(!app.view.status_is_error);
    let calls = fs::read_to_string(&log).unwrap_or_default();
    assert!(!calls.contains("focus"), "{calls}");
}

/// A Dispatch that came to this computer is followed to its agent here.
#[test]
fn f_on_a_copy_jumps_to_the_agent_that_works_here() {
    let mut both = Joining::new();
    let board = both.demo.id;
    let item = both
        .mac
        .store
        .create_item(board, &sample_new_item("here"), None)
        .expect("item");
    let key = item.key.clone();
    both.mac
        .store
        .move_item(board, &key, Status::Ready)
        .expect("ready");
    let start: StartPayload = serde_json::from_value(
        TestDispatch {
            key: key.clone(),
            ..TestDispatch::default()
        }
        .start(),
    )
    .expect("a start");
    let dispatch = both
        .mac
        .store
        .in_one_transaction(|handling| {
            let dispatch = handling.dispatch(NewDispatch {
                board_id: board,
                machine: "mini",
                start: &start,
                file: None,
                replaces: None,
                turn: None,
            })?;
            handling.agent_has_started(&dispatch, "mini-dev")?;
            Ok(dispatch)
        })
        .expect("dispatch");
    let message = Incoming {
        id: dispatch.id.clone(),
        board: both.joined.hub_id.clone(),
        from: both.joined.main_machine_id.clone(),
        kind: "start".to_string(),
        sent_at: "2026-12-31T00:00:00Z".to_string(),
        payload: serde_json::to_value(&start).expect("json"),
        ..Incoming::default()
    };
    both.mini
        .store
        .in_one_transaction(|handling| {
            let received = handling.receive_start(&message)?.expect("start");
            handling.have_started(both.joined.board_id, &received)
        })
        .expect("receive");
    both.mini
        .store
        .start_item_link(
            both.joined.board_id,
            &key,
            "w2",
            "w2:p1",
            Some("w2:t1"),
            "mini-dev",
        )
        .expect("link here");
    both.check_in();
    let log = both.mini.dir.path().join("calls");
    let script = format!(
        r#"echo "$*" >> '{}'
case "$1 $2" in
  "agent focus") echo '{{"result":{{}}}}' ;;
  *) echo '{{"result":{{"agents":[]}}}}' ;;
esac"#,
        log.display()
    );
    herdr_running(both.mini.dir.path(), &script);
    let mut app = open_here(&both, Config::default());
    app.select_item(&key);
    press(&mut app, KeyCode::Char('f'));
    assert!(!app.view.status_is_error, "{}", app.view.status);
    assert_eq!(said(&app), format!("focused agent mini-dev of {key}"));
    let calls = fs::read_to_string(&log).unwrap_or_default();
    assert!(
        calls.lines().any(|line| line == "agent focus mini-dev"),
        "{calls}"
    );
}

/// The cycle time of a Done item is in the copy, so the board of another Machine shows it as
/// its Main Machine does, on the card and in the details.
#[test]
fn a_done_item_of_the_copy_shows_its_cycle_time() {
    let busy = Busy::new();
    let mut app = open_here(&busy.both, Config::default());
    let done = app
        .view
        .items
        .iter()
        .find(|item| item.title == "over")
        .expect("the done item")
        .clone();
    assert_eq!(done.status, Status::Done);
    let cycle = app.view.cycle_time(&done).expect("a cycle time");
    assert!(cycle.minutes() >= 0);
    let board = shown(&app);
    assert!(board.contains("  3pt · P3 · <1m"), "{board}");
    app.select_item(&done.key);
    press(&mut app, KeyCode::Enter);
    let details = shown(&app).replace(' ', "");
    assert!(details.contains("cycletime"), "{details}");
    assert!(details.contains("<1m·"), "{details}");
}

/// An acceptance that waits in the Check Queue of the Main Machine shows its place on the copy
/// as well, from what the copy has written down.
#[test]
fn a_copy_shows_where_an_acceptance_waits() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("scrum.db");
    let mut store = Store::open(&path).expect("store");
    let board = store
        .get_or_create_board("demo", "Demo", None)
        .expect("board");
    let item = store
        .create_item(board.id, &sample_new_item("work"), None)
        .expect("item");
    store
        .show_acceptances(board.id, &[(item.id, 2)], Timestamp::now())
        .expect("show");
    let copy = store.copy_of_board(board.id).expect("copy");
    let copy = Store::open_copy(&copy.database).expect("open copy");
    let board = copy.list_boards().expect("boards").remove(0);
    let mut app = App::for_board(copy, board, Config::default());
    app.reload();
    assert_eq!(app.view.acceptances_ahead.get(&item.id), Some(&2));
    assert_eq!(app.view.checks_ahead(item.id), Some(2));
}
