//! Desktop notifications, above all that it is Your Turn with an item.

use std::collections::HashSet;
use std::process::Command;

use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};

use super::arrived_reports;
use super::warnings as own_warnings;
use crate::config::{Config, NotificationsConfig};
use crate::domain::{Automation, Board, EventKind, Message, Value};
use crate::process;
use crate::store::{Store, StoreError};

/// What becomes of a notification that this process fails to send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Undelivered {
    /// Nobody tries again: a notifier that does not work would complain with
    /// every sync.
    Drop,
    /// The next sync sends it. This process may belong to an agent, whose sandbox
    /// does not let it start the notifier.
    LeaveToSync,
}

/// Notify the human of every item on a board that has come to need them, and of what they have
/// written and an agent on another Machine did not get.
///
/// Everything that may have changed that calls this, and so does every sync. It
/// goes by the history of the items and not by what the caller has done, so it
/// does not matter which of them comes first; the others find the event claimed.
///
/// Returns what went wrong. That never keeps anybody from their work.
pub fn announce(
    store: &Store,
    board: &Board,
    config: &Config,
    undelivered: Undelivered,
) -> Vec<Message> {
    let mut warnings = Vec::new();
    if config.notifications.enabled
        && let Err(error) = try_announce(store, board, config, undelivered, &mut warnings)
    {
        let error = format!("{error:#}");
        warnings.push(own_warnings::notifications_failed(&error));
    }
    warnings
}

/// The keys of the items on a board that wait for the human now, by the same rules
/// but whether or not they were notified, see [`Store::your_turns`]. What another Machine has
/// finished and cannot be taken in here is among them.
pub fn your_turns(
    store: &Store,
    board: &Board,
    config: &Config,
) -> Result<HashSet<String>, StoreError> {
    let mut turns = store.your_turns(board.id, automation(board, config))?;
    // Whoever shows the details says it if this cannot be read.
    turns.extend(arrived_reports::held_up(store, board).unwrap_or_default());
    Ok(turns)
}

fn automation(board: &Board, config: &Config) -> Automation {
    Automation {
        review: config.review_for(&board.slug).auto,
        facilitator: config.facilitator_for(&board.slug).enabled,
    }
}

fn try_announce(
    store: &Store,
    board: &Board,
    config: &Config,
    undelivered: Undelivered,
    warnings: &mut Vec<Message>,
) -> anyhow::Result<()> {
    let by = automation(board, config);
    let title = notification_title(Some(&board.slug));
    for event in store.undecided_turns(board.id, by)? {
        let Some(reason) = event.reason_with(by, |name| config.display_name(name).to_string())
        else {
            continue;
        };
        if !store.claim_announcement(event.id)? {
            continue;
        }
        let body = format!("{} needs you: {reason}", event.key);
        if let Err(error) = notify(&config.notifications, &title, &body) {
            warnings.push(own_warnings::notification_failed(&error));
            if undelivered == Undelivered::LeaveToSync {
                store.release_announcement(event.id)?;
                // The others would fail as well.
                break;
            }
        }
    }
    // The Facilitator tells them once that lasts too long, as for an item in progress.
    let waits = match by.facilitator {
        true => Vec::new(),
        false => store.undecided_waits(board.id)?,
    };
    for (event_id, waiting) in waits {
        if !store.claim_announcement(event_id)? {
            continue;
        }
        let reason = waiting
            .wait
            .reason_with(|name| config.display_name(name).to_string());
        let body = format!("{} needs you: {}", waiting.key, reason);
        if let Err(error) = notify(&config.notifications, &title, &body) {
            warnings.push(own_warnings::notification_failed(&error));
            if undelivered == Undelivered::LeaveToSync {
                store.release_announcement(event_id)?;
                break;
            }
        }
    }
    for prompt in store.unannounced_prompts(board.id)? {
        if !store.claim_announcement(prompt.event_id)? {
            continue;
        }
        let body = format!("{}: {}", prompt.key, prompt_note(&prompt.note, config));
        if let Err(error) = notify(&config.notifications, &title, &body) {
            warnings.push(own_warnings::notification_failed(&error));
            if undelivered == Undelivered::LeaveToSync {
                store.release_announcement(prompt.event_id)?;
                break;
            }
        }
    }
    Ok(())
}

/// `text` with the aliases of the Machines for the places where their name stands as a word of
/// its own, outside of backticked commands. The CLI and the history keep the real names.
pub fn with_aliases(text: &str, config: &Config) -> String {
    let aliases = config.machine_aliases();
    if aliases.is_empty() {
        return text.to_string();
    }
    let is_name_char = |c: char| c.is_ascii_alphanumeric() || c == '-';
    let mut output = String::with_capacity(text.len());
    let mut at = 0;
    let mut in_code = false;
    let mut before = None;
    while at < text.len() {
        let rest = &text[at..];
        let here = rest.chars().next().expect("a character");
        if here == '`' {
            in_code = !in_code;
            output.push(here);
            before = Some(here);
            at += here.len_utf8();
            continue;
        }
        if !in_code
            && !before.is_some_and(is_name_char)
            && before != Some('.')
            && before != Some('[')
        {
            let found = aliases.iter().find(|(name, _)| {
                rest.starts_with(name.as_str())
                    && !rest[name.len()..].chars().next().is_some_and(is_name_char)
            });
            if let Some((name, alias)) = found {
                output.push_str(alias);
                before = alias.chars().last();
                at += name.len();
                continue;
            }
        }
        output.push(here);
        before = Some(here);
        at += here.len_utf8();
    }
    output
}

/// The note of a prompt that did not arrive, with the alias of the Machine that did not deliver
/// it.
fn prompt_note(note: &str, config: &Config) -> String {
    let Some(mut message) = EventKind::PromptNotDelivered.read_note(note) else {
        return note.to_string();
    };
    if let Some(Value::Text(machine)) = message.values.first_mut() {
        *machine = config.display_name(machine).to_string();
    }
    message.to_string()
}

/// The local time, with the day unless it is today.
pub fn as_of(at: Timestamp) -> String {
    let at = at.to_zoned_datetime(TimeZone::system());
    let is_today = at.date() == ZonedDateTime::now().date();
    let format = if is_today { "%H:%M" } else { "%Y-%m-%d %H:%M" };
    at.strftime(format).to_string()
}

/// `herdr-scrum`, or `herdr-scrum · <board>`.
pub fn notification_title(board: Option<&str>) -> String {
    match board {
        Some(board) => format!("herdr-scrum · {board}"),
        None => "herdr-scrum".to_string(),
    }
}

/// Send one desktop notification through `[notifications] command` or the
/// platform default.
pub fn notify(config: &NotificationsConfig, title: &str, body: &str) -> Result<(), String> {
    match &config.command {
        Some(program) => run_notifier(program, &[title, body]),
        None => platform_notify(title, body),
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn run_notifier(program: &str, args: &[&str]) -> Result<(), String> {
    let output = process::output(Command::new(program).args(args))
        .map_err(|error| format!("run {program}: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        Err(format!(
            "{program} exited with {}: {}",
            output.status,
            stderr.trim()
        ))
    }
}

#[cfg(target_os = "macos")]
fn platform_notify(title: &str, body: &str) -> Result<(), String> {
    let script = format!(
        "display notification \"{}\" with title \"{}\"",
        escape_applescript(body),
        escape_applescript(title)
    );
    run_notifier("osascript", &["-e", &script])
}

#[cfg(target_os = "macos")]
fn escape_applescript(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(target_os = "linux")]
fn platform_notify(title: &str, body: &str) -> Result<(), String> {
    run_notifier("notify-send", &[title, body])
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn platform_notify(_title: &str, _body: &str) -> Result<(), String> {
    Err(
        "desktop notifications are not supported on this platform; set notifications.command"
            .to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{ItemKind, NewItem, Status};
    use crate::test_fake::write_fake;
    use std::fs;
    use std::path::Path;

    fn script(dir: &Path, body: &str) -> String {
        let path = dir.join("notify");
        write_fake(&path, body);
        path.to_string_lossy().into_owned()
    }

    /// S-1 is blocked by its own agent, and `script` sends the notifications.
    fn blocked(script_body: &str, dir: &Path) -> (Store, Board, Config) {
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", None).unwrap();
        let new = NewItem {
            kind: ItemKind::Task,
            title: "work".to_string(),
            description: None,
            acceptance: None,
            priority: 2,
            points: None,
            difficulty: None,
            labels: vec![],
            external_ref: None,
            workspace_id: None,
            pane_id: None,
            tab_id: None,
            agent_name: None,
            due_on: None,
            estimate_minutes: None,
            spent_minutes: None,
            goal_item: false,
            machine: None,
        };
        let key = store.create_item(board.id, &new, None).expect("item").key;
        store.move_item(board.id, &key, Status::Ready).unwrap();
        store
            .start_item_link(board.id, &key, "w1", "w1:p1", None, "dev")
            .expect("start");
        store
            .block_item(board.id, &key, Some("which key?"), Some("w1:p1"))
            .expect("block");
        let config = Config {
            notifications: NotificationsConfig {
                enabled: true,
                command: Some(script(dir, script_body)),
            },
            ..Config::default()
        };
        (store, board, config)
    }

    #[test]
    fn aliases_replace_machines_outside_commands_and_keep_names_in_messages() {
        let config: Config = toml::from_str(
            "[machines.mini]\nalias = \"M6 主机\"\n[machines.next-m6]\nalias = \"M4\"\n",
        )
        .expect("config");
        assert_eq!(
            with_aliases(
                "blocked (on mini) · mini-2 · next-m6: `hub away mini`",
                &config
            ),
            "blocked (on M6 主机) · mini-2 · M4: `hub away mini`"
        );
        assert_eq!(
            with_aliases("no machine named mint is registered", &config),
            "no machine named mint is registered"
        );
        // The note of a prompt that did not arrive names the machine that did not deliver it.
        let note = crate::domain::Undeliverable::Exited
            .note("mini", "please retry")
            .to_string();
        assert_eq!(
            prompt_note(&note, &config),
            "not delivered by M6 主机, the agent has exited: please retry"
        );
    }

    #[test]
    fn an_item_that_needs_the_human_is_announced_once() {
        let temp = tempfile::tempdir().expect("tempdir");
        let log = temp.path().join("calls");
        let body = format!(
            "#!/bin/sh\nprintf '%s|%s\\n' \"$1\" \"$2\" >> '{}'\n",
            log.display()
        );
        let (store, board, mut config) = blocked(&body, temp.path());

        config.notifications.enabled = false;
        assert!(announce(&store, &board, &config, Undelivered::Drop).is_empty());
        assert!(!log.exists());

        config.notifications.enabled = true;
        for undelivered in [Undelivered::Drop, Undelivered::LeaveToSync] {
            assert!(announce(&store, &board, &config, undelivered).is_empty());
        }
        assert_eq!(
            fs::read_to_string(&log).expect("read log"),
            "herdr-scrum · demo|S-1 needs you: blocked · which key?\n"
        );
    }

    #[test]
    fn a_failing_command_is_reported_and_may_be_left_to_the_next_sync() {
        let temp = tempfile::tempdir().expect("tempdir");
        let body = "#!/bin/sh\necho boom >&2\nexit 3\n";
        let (store, board, config) = blocked(body, temp.path());
        let fails = |undelivered| {
            let warnings = announce(&store, &board, &config, undelivered);
            if let Some(warning) = warnings.first() {
                let warning = warning.to_string();
                assert!(warning.contains("exited with"), "{warning}");
                assert!(warning.contains("boom"), "{warning}");
            }
            warnings.len()
        };
        assert_eq!(fails(Undelivered::LeaveToSync), 1);
        assert_eq!(fails(Undelivered::LeaveToSync), 1);
        assert_eq!(fails(Undelivered::Drop), 1);
        assert_eq!(fails(Undelivered::Drop), 0);
    }
}
