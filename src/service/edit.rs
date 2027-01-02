//! Editing an item as text, in the human's editor.

use std::path::Path;

use anyhow::{anyhow, bail};
use jiff::civil::Date;

use super::assign::{EditedItem, update_item_since};
use super::unsaved::{UnsavedText, editor_command};
use crate::config::{Config, unsaved_dir};
use crate::domain::{Board, Difficulty, EditedField, Item, ItemEdit, ItemKind, machine_name};
use crate::store::Store;

/// Let the human edit the item, and save the fields that they have changed. The others keep what
/// they have on the board by then, which may be new. A text that cannot be saved is kept, and the
/// error is an [`Unsaved`](super::Unsaved). That includes one with a field that somebody else has
/// changed in the meantime: the next edit says so, and then the human decides.
///
/// `caller_pane` is as for [`Store::update_item`]: an agent can name a program of its own as the
/// editor.
pub fn edit_item_interactive(
    store: &mut Store,
    board: &Board,
    config: &Config,
    key: &str,
    caller_pane: Option<&str>,
) -> anyhow::Result<EditedItem> {
    let (unsaved, editor) = (unsaved_dir(), editor_command());
    edit_item(store, board, config, key, caller_pane, &unsaved, &editor)
}

fn edit_item(
    store: &mut Store,
    board: &Board,
    config: &Config,
    key: &str,
    caller_pane: Option<&str>,
    unsaved: &Path,
    editor: &str,
) -> anyhow::Result<EditedItem> {
    let item = store
        .get_item(board.id, key)?
        .ok_or_else(|| anyhow!("item not found: {key}"))?;
    let current = render_template(&item);
    let mut edit = UnsavedText::open(unsaved, board, key, key, &current)?;
    let saved = edit_text(&mut edit, &item, editor)
        .and_then(|changed| update_item_since(store, config, &item, &changed, caller_pane));
    match saved {
        Ok(edited) => {
            edit.saved();
            Ok(edited)
        }
        Err(problem) => Err(edit.keep(&current, problem)),
    }
}

/// Open the editor with the text of `item`, or with what an earlier edit left of it. Returns what
/// the human has changed since they began.
pub(super) fn edit_text(
    edit: &mut UnsavedText,
    item: &Item,
    editor: &str,
) -> anyhow::Result<ItemEdit> {
    let key = &item.key;
    let current = render_template(item);
    let start = edit.kept().unwrap_or(&current).to_string();
    let changed = changed_fields(edit.before(), &current);
    let remark = (!changed.is_empty()).then(|| {
        format!(
            "{key} has changed on the board since you started: {}. Saving replaces that if you have \
             changed the same field, and keeps it otherwise.",
            changed.join(", ")
        )
    });
    let text = edit.edit(editor, &start, remark.as_deref())?;
    if text.trim().is_empty() {
        bail!("the file is empty, so {key} stays as it is");
    }
    changed_by_human(&text, edit.before(), item)
}

/// What the human has changed in `text`, which they began `before` with. The `item` is there for
/// one that cannot be read any more.
pub(super) fn changed_by_human(text: &str, before: &str, item: &Item) -> anyhow::Result<ItemEdit> {
    let given = parse_template(text)?;
    let before = parse_whole(before).unwrap_or_else(|_| ItemEdit::of(item));
    Ok(given.without(&before))
}

/// The fields that differ between two templates.
pub(super) fn changed_fields(before: &str, now: &str) -> Vec<&'static str> {
    match (parse_whole(before), parse_whole(now)) {
        (Ok(before), Ok(now)) => now.without(&before).fields(),
        _ => Vec::new(),
    }
}

/// What a template says that nobody has edited: no line with a Machine means that there is none.
fn parse_whole(text: &str) -> anyhow::Result<ItemEdit> {
    let mut edit = parse_template(text)?;
    edit.machine.get_or_insert(None);
    Ok(edit)
}

pub fn render_template(item: &Item) -> String {
    render(&template_of(item))
}

/// What the template of an item says. Who has one computer never sees the field for the Machine.
pub(super) fn template_of(item: &Item) -> ItemEdit {
    ItemEdit {
        machine: item.machine.clone().map(Some),
        ..ItemEdit::of(item)
    }
}

/// The template that [`read_template`] reads as this `edit`, which sets every field. Without a
/// Machine, it has no line for that.
pub(super) fn render(edit: &ItemEdit) -> String {
    let of = |field| edit.text_of(field).unwrap_or_default();
    let machine = edit.text_of(EditedField::Machine);
    let machine = machine.map(|name| format!("machine: {name}\n"));

    format!(
        "title: {title}\n\
         kind: {kind}\n\
         priority: {priority}\n\
         points: {points}\n\
         difficulty: {difficulty}\n\
         labels: {labels}\n\
         external_ref: {external_ref}\n\
         due_on: {due_on}\n\
         estimate_minutes: {estimate_minutes}\n\
         spent_minutes: {spent_minutes}\n\
         {machine}\
         \n\
         # Description\n\
         {description}\n\
         \n\
         # Acceptance\n\
         {acceptance}\n",
        title = of(EditedField::Title),
        kind = of(EditedField::Kind),
        priority = of(EditedField::Priority),
        points = of(EditedField::Points),
        difficulty = of(EditedField::Difficulty),
        labels = of(EditedField::Labels),
        external_ref = of(EditedField::ExternalRef),
        due_on = of(EditedField::DueOn),
        estimate_minutes = of(EditedField::EstimateMinutes),
        spent_minutes = of(EditedField::SpentMinutes),
        machine = machine.unwrap_or_default(),
        description = escape_text(&of(EditedField::Description)),
        acceptance = escape_text(&of(EditedField::Acceptance)),
    )
}

/// Whether a line is one of the headings that divide the template, which a description or
/// acceptance criteria can have as well. Then it gets a backslash in front in the template.
fn is_heading(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.eq_ignore_ascii_case("# description") || trimmed.eq_ignore_ascii_case("# acceptance")
}

/// Write the text of a section into the template so that [`parse_template`] reads it back as it
/// was. A heading gets a backslash in front, and a line that already starts with one gets
/// another, as in Markdown.
fn escape_text(text: &str) -> String {
    text.lines()
        .map(|line| match line.starts_with('\\') || is_heading(line) {
            true => format!("\\{line}"),
            false => line.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Read a line of a section that [`escape_text`] has written.
fn unescape_line(line: &str) -> &str {
    if line.starts_with("\\\\") {
        &line[1..]
    } else if let Some(rest) = line.strip_prefix('\\')
        && is_heading(rest)
    {
        rest
    } else {
        line
    }
}

/// Read an edited template. It sets every field, except for the Machine if that has no line. The
/// error names every field that is wrong.
pub fn parse_template(text: &str) -> anyhow::Result<ItemEdit> {
    let (edit, problems) = read_template(text);
    if !problems.is_empty() {
        bail!(problems.join("; "));
    }
    Ok(edit)
}

/// The same with what is wrong with it. A field that is wrong has the value that it has without a
/// line, except for too many points.
pub(super) fn read_template(text: &str) -> (ItemEdit, Vec<String>) {
    let mut title = "";
    let mut kind = ItemKind::Task;
    let mut priority = 3;
    let mut points = None;
    let mut difficulty = None;
    let mut labels = Vec::new();
    let mut external_ref = None;
    let mut due_on = None;
    let mut estimate_minutes = None;
    let mut spent_minutes = None;
    let mut machine = None;
    let mut section = Section::Header;
    let mut description = Vec::new();
    let mut acceptance = Vec::new();
    let mut problems = Vec::new();
    let mut stray = None;

    for line in text.lines() {
        let trimmed = line.trim();

        if trimmed.eq_ignore_ascii_case("# description") {
            section = Section::Description;
            continue;
        }
        if trimmed.eq_ignore_ascii_case("# acceptance") {
            section = Section::Acceptance;
            continue;
        }

        match section {
            Section::Header if trimmed.is_empty() => {}
            Section::Header => {
                let (name, value) = trimmed.split_once(':').unwrap_or((trimmed, ""));
                let value = value.trim();
                let given = Some(value).filter(|value| !matches!(*value, "" | "-"));
                let mut wrong = |rule: &str| {
                    let name = name.trim().to_ascii_lowercase();
                    problems.push(format!("{name} must be {rule}, not \"{value}\""));
                };

                match name.trim().to_ascii_lowercase().as_str() {
                    "title" => title = value,
                    "kind" => match value.parse() {
                        Ok(value) => kind = value,
                        Err(_) => {
                            let kinds = ItemKind::ALL.map(ItemKind::as_str).join(", ");
                            wrong(&format!("one of {kinds}"));
                        }
                    },
                    "priority" => match value.parse() {
                        Ok(value @ 1..=5) => priority = value,
                        _ => wrong("a number from 1 to 5"),
                    },
                    "points" => match given.map(str::parse).transpose() {
                        Ok(value) => {
                            points = value;
                            if value.is_some_and(|value| value > 100) {
                                wrong("a number from 0 to 100");
                            }
                        }
                        Err(_) => wrong("a number from 0 to 100"),
                    },
                    "difficulty" => match given.map(str::parse).transpose() {
                        Ok(value) => difficulty = value,
                        Err(_) => wrong(&format!("one of {}, or empty", Difficulty::names())),
                    },
                    "labels" => {
                        labels = value
                            .split(',')
                            .map(str::trim)
                            .filter(|label| !label.is_empty())
                            .map(str::to_string)
                            .collect();
                    }
                    "external_ref" => {
                        external_ref = (!value.is_empty()).then(|| value.to_string());
                    }
                    "due_on" => match given.map(str::parse::<Date>).transpose() {
                        Ok(date) => due_on = date.map(|date| date.to_string()),
                        Err(_) => wrong("a date like 2026-12-31"),
                    },
                    "estimate_minutes" => match given.map(str::parse).transpose() {
                        Ok(value) => estimate_minutes = value,
                        Err(_) => wrong("a number of minutes"),
                    },
                    "spent_minutes" => match given.map(str::parse).transpose() {
                        Ok(value) => spent_minutes = value,
                        Err(_) => wrong("a number of minutes"),
                    },
                    "machine" => match given.map(machine_name).transpose() {
                        Ok(value) => machine = Some(value),
                        Err(_) => wrong("1 to 32 lowercase letters, digits or hyphens"),
                    },
                    // Without its heading, a whole description ends up here.
                    _ => {
                        stray.get_or_insert(trimmed);
                    }
                }
            }
            Section::Description => description.push(unescape_line(line)),
            Section::Acceptance => acceptance.push(unescape_line(line)),
        }
    }

    if title.is_empty() {
        problems.insert(0, "title must not be empty".to_string());
    }
    if let Some(line) = stray {
        problems.push(format!(
            "\"{line}\" is not a field; other text belongs below # Description or # Acceptance"
        ));
    }

    let edit = ItemEdit {
        title: Some(title.to_string()),
        kind: Some(kind),
        priority: Some(priority),
        points: Some(points),
        difficulty: Some(difficulty),
        description: Some(section_text(&description)),
        acceptance: Some(section_text(&acceptance)),
        labels: Some(labels),
        external_ref: Some(external_ref),
        due_on: Some(due_on),
        estimate_minutes: Some(estimate_minutes),
        spent_minutes: Some(spent_minutes),
        machine,
        base_branch: None,
        parent: None,
    };
    (edit, problems)
}

fn section_text(lines: &[&str]) -> Option<String> {
    let text = lines.join("\n").trim().to_string();
    if text.is_empty() { None } else { Some(text) }
}

enum Section {
    Header,
    Description,
    Acceptance,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Item, NewItem, Status};
    use crate::service::Unsaved;
    use crate::store::connect_to_sample_hub;

    fn item() -> Item {
        Item {
            id: 1,
            board_id: 1,
            key: "S-1".to_string(),
            kind: ItemKind::Bug,
            title: "Fix login".to_string(),
            description: Some("Session expires.".to_string()),
            acceptance: Some("Stay signed in.".to_string()),
            status: Status::Ready,
            priority: 2,
            points: Some(3),
            difficulty: None,
            sprint_id: None,
            workspace_id: None,
            pane_id: None,
            tab_id: None,
            agent_name: None,
            blocked_by: None,
            labels: vec!["auth".to_string(), "web".to_string()],
            external_ref: None,
            created_at: "2026-12-10T00:00:00Z".to_string(),
            updated_at: "2026-12-10T00:00:00Z".to_string(),
            completed_at: None,
            archived_at: None,
            rank: 0,
            parent_id: None,
            due_on: None,
            estimate_minutes: None,
            spent_minutes: None,
            awaiting_agent_work: false,
            waiting: None,
            base_branch: None,
            goal_item: false,
            machine: None,
            always_worktree: false,
            branch: None,
        }
    }

    #[test]
    fn template_round_trips() {
        let item = item();
        let edit = parse_template(&render_template(&item)).expect("parse");
        assert_eq!(edit.title, Some(item.title));
        assert_eq!(edit.kind, Some(item.kind));
        assert_eq!(edit.priority, Some(item.priority));
        assert_eq!(edit.points, Some(item.points));
        assert_eq!(edit.difficulty, Some(item.difficulty));
        assert_eq!(edit.description, Some(item.description));
        assert_eq!(edit.acceptance, Some(item.acceptance));
        assert_eq!(edit.labels, Some(item.labels));
    }

    /// A description or acceptance criteria from an imported issue can have a line that the
    /// template would take for its own heading.
    #[test]
    fn headings_in_the_text_round_trip() {
        let mut item = item();
        item.description = Some(
            "Before the change:\n# Acceptance\n- stays in the description\n  # DESCRIPTION\n\
             \\ leading backslash\n\\\\ two of them"
                .to_string(),
        );
        item.acceptance = Some("# description\nnot the description\n# acceptance".to_string());
        let rendered = render_template(&item);
        let edit = parse_template(&rendered).expect("parse");
        assert_eq!(edit.description, Some(item.description));
        assert_eq!(edit.acceptance, Some(item.acceptance));
        assert_eq!(changed_fields(&rendered, &rendered), [""; 0]);
    }

    #[test]
    fn saving_another_field_keeps_a_heading_in_the_text() {
        let (root, mut store, board) = desk();
        let config = Config::default();
        let unsaved = root.path().join("unsaved");
        let description = "Steps:\n# Acceptance\n- keep this line\n# Description\nand this";
        let acceptance = "When:\n# Description\nstill acceptance";
        let change = ItemEdit {
            description: Some(Some(description.to_string())),
            acceptance: Some(Some(acceptance.to_string())),
            ..ItemEdit::default()
        };
        store.update_item(board.id, "S-1", &change, None).unwrap();

        let editor = replacing("priority: 2", "priority: 1");
        let edited =
            edit_item(&mut store, &board, &config, "S-1", None, &unsaved, &editor).unwrap();
        assert_eq!(edited.item.priority, 1);
        assert_eq!(edited.item.description.as_deref(), Some(description));
        assert_eq!(edited.item.acceptance.as_deref(), Some(acceptance));
    }

    #[test]
    fn only_an_assigned_item_has_a_line_with_its_machine() {
        let mut item = item();
        let without = render_template(&item);
        assert!(!without.contains("machine"), "{without}");
        assert_eq!(parse_template(&without).expect("parse").machine, None);

        item.machine = Some("mini".to_string());
        let with = render_template(&item);
        assert!(
            with.contains("\nmachine: mini\n\n# Description\n"),
            "{with}"
        );
        let parsed = parse_template(&with).expect("parse");
        assert_eq!(parsed.machine, Some(Some("mini".to_string())));
        assert_eq!(changed_fields(&without, &with), ["machine"]);

        // It can also be written into the text, or emptied.
        let cleared = parse_template("title: t\nmachine:\n").expect("parse");
        assert_eq!(cleared.machine, Some(None));
        assert_eq!(changed_fields(&without, &with.replace("mini", "")), [""; 0]);
        let error = parse_template("title: t\nmachine: Mac mini\n").expect_err("a name");
        assert_eq!(
            error.to_string(),
            "machine must be 1 to 32 lowercase letters, digits or hyphens, not \"Mac mini\""
        );
    }

    #[test]
    fn parses_edited_text() {
        let text = "title: New title\nkind: spike\npriority: 1\npoints: 5\nlabels: a, b\n\n# Description\nLine one.\n\nLine two.\n\n# Acceptance\nDone.\n";
        let edit = parse_template(text).expect("parse");
        assert_eq!(edit.title.as_deref(), Some("New title"));
        assert_eq!(edit.kind, Some(ItemKind::Spike));
        assert_eq!(edit.priority, Some(1));
        assert_eq!(edit.points, Some(Some(5)));
        let description = "Line one.\n\nLine two.".to_string();
        assert_eq!(edit.description, Some(Some(description)));
        assert_eq!(edit.acceptance, Some(Some("Done.".to_string())));
        assert_eq!(edit.labels, Some(vec!["a".to_string(), "b".to_string()]));
    }

    #[test]
    fn points_can_be_cleared() {
        let text = "title: t\npoints:\n";
        let edit = parse_template(text).expect("parse");
        assert_eq!(edit.points, Some(None));
    }

    #[test]
    fn the_difficulty_can_be_set_changed_and_cleared() {
        let mut item = item();
        let without = render_template(&item);
        // The human sees that there is such a field before anybody has filled it in.
        assert!(without.contains("\ndifficulty: \n"), "{without}");
        let parsed = parse_template(&without).expect("parse");
        assert_eq!(parsed.difficulty, Some(None));

        item.difficulty = Some(Difficulty::Hard);
        let with = render_template(&item);
        assert!(with.contains("\ndifficulty: hard\n"), "{with}");
        let parsed = parse_template(&with).expect("parse");
        assert_eq!(parsed.difficulty, Some(Some(Difficulty::Hard)));
        assert_eq!(changed_fields(&without, &with), ["difficulty"]);
        for none in ["", "-"] {
            let text = format!("title: t\ndifficulty: {none}\n");
            let parsed = parse_template(&text).expect("parse");
            assert_eq!(parsed.difficulty, Some(None));
        }
        let error = parse_template("title: t\ndifficulty: tricky\n").expect_err("a name");
        assert_eq!(
            error.to_string(),
            "difficulty must be one of easy, medium, hard, or empty, not \"tricky\""
        );
    }

    #[test]
    fn external_ref_round_trips_through_the_template() {
        let mut value = item();
        value.external_ref = Some("github:o/r#7".to_string());
        let rendered = render_template(&value);
        assert!(rendered.contains("external_ref: github:o/r#7"));
        let edit = parse_template(&rendered).expect("parse");
        assert_eq!(edit.external_ref, Some(value.external_ref));
    }

    /// Dates are compared as texts, and sent to other machines as they are here.
    #[test]
    fn a_date_is_written_in_one_way_however_it_was_entered() {
        for entered in ["2027-01-31", "20270131", "2027-01-31T10:00"] {
            let edit = parse_template(&format!("title: t\ndue_on: {entered}\n"));
            let expected = Some(Some("2027-01-31".to_string()));
            assert_eq!(edit.expect("parse").due_on, expected, "{entered}");
        }
    }

    #[test]
    fn every_field_that_is_wrong_is_named() {
        let text = "title:\nkind: epic\npriority: high\npoints: 101\ndue_on: soon\n\
                    estimate_minutes: 2h\nspent_minutes: -1\npriorty: 2\n\n# Description\nText.\n";
        let error = parse_template(text).unwrap_err().to_string();
        assert_eq!(
            error.split("; ").collect::<Vec<_>>(),
            [
                "title must not be empty",
                "kind must be one of story, task, bug, infra, spike, improvement, not \"epic\"",
                "priority must be a number from 1 to 5, not \"high\"",
                "points must be a number from 0 to 100, not \"101\"",
                "due_on must be a date like 2026-12-31, not \"soon\"",
                "estimate_minutes must be a number of minutes, not \"2h\"",
                "spent_minutes must be a number of minutes, not \"-1\"",
                "\"priorty: 2\" is not a field",
                "other text belongs below # Description or # Acceptance",
            ]
        );
        for priority in ["0", "6", ""] {
            let text = format!("title: t\npriority: {priority}\n");
            assert!(parse_template(&text).is_err(), "{priority:?}");
        }
        // It used to be dropped without a word.
        assert!(parse_template("title: t\n\nA description without its heading.\n").is_err());
        let edit = parse_template("title: t\npoints: -\ndue_on: -\nestimate_minutes: -\n");
        assert_eq!(edit.unwrap().due_on, Some(None));
    }

    /// A board with S-1 in a file, so that its database can refuse a write.
    fn desk() -> (tempfile::TempDir, Store, Board) {
        let root = tempfile::tempdir().expect("tempdir");
        let mut store = Store::open(&root.path().join("scrum.db")).expect("store");
        let board = store.get_or_create_board("demo", "Demo", None).unwrap();
        let item = item();
        let new = NewItem {
            kind: item.kind,
            title: item.title,
            description: item.description,
            acceptance: item.acceptance,
            priority: item.priority,
            points: item.points,
            difficulty: item.difficulty,
            labels: item.labels,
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
        store.create_item(board.id, &new, None).unwrap();
        (root, store, board)
    }

    /// An editor that replaces one text by another.
    fn replacing(from: &str, to: &str) -> String {
        format!("f() {{ sed 's/{from}/{to}/' \"$1\" > \"$1.x\" && mv \"$1.x\" \"$1\"; }}; f")
    }

    #[test]
    fn a_save_that_the_database_refuses_can_be_repeated() {
        let (root, mut store, board) = desk();
        let config = Config::default();
        let unsaved = root.path().join("unsaved");
        let db = rusqlite::Connection::open(root.path().join("scrum.db")).unwrap();
        db.execute_batch(
            "CREATE TRIGGER refuse BEFORE UPDATE ON item
             BEGIN SELECT RAISE(ABORT, 'not today'); END",
        )
        .unwrap();
        let editor = replacing("Session expires", "Session expires after an hour");
        let error =
            edit_item(&mut store, &board, &config, "S-1", None, &unsaved, &editor).unwrap_err();
        let kept: &Unsaved = error.downcast_ref().expect("unsaved");
        assert!(kept.problem.contains("not today"), "{}", kept.problem);
        let text = std::fs::read_to_string(&kept.path).unwrap();
        assert!(text.contains("Session expires after an hour."), "{text}");

        db.execute_batch("DROP TRIGGER refuse").unwrap();
        let edited = edit_item(&mut store, &board, &config, "S-1", None, &unsaved, "true").unwrap();
        let description = edited.item.description.as_deref();
        assert_eq!(description, Some("Session expires after an hour."));
        assert_eq!(std::fs::read_dir(&unsaved).unwrap().count(), 0);
    }

    /// This is what `e` on the board does as well.
    #[test]
    fn the_editor_sets_changes_and_clears_the_difficulty() {
        let (root, mut store, board) = desk();
        let config = Config::default();
        let unsaved = root.path().join("unsaved");
        for (from, to, expected) in [
            ("", "easy", Some(Difficulty::Easy)),
            ("easy", "hard", Some(Difficulty::Hard)),
            ("hard", "", None),
        ] {
            let editor = replacing(
                &format!("^difficulty: {from}$"),
                &format!("difficulty: {to}"),
            );
            let edited = edit_item(&mut store, &board, &config, "S-1", None, &unsaved, &editor)
                .expect("save");
            let item = edited.item;
            assert_eq!(item.difficulty, expected, "{from:?} to {to:?}");
            assert_eq!(item.points, Some(3));
        }
    }

    #[test]
    fn going_on_tells_what_has_changed_on_the_board() {
        let (root, mut store, board) = desk();
        let config = Config::default();
        let unsaved = root.path().join("unsaved");
        let editor = replacing("priority: 2", "priority: high");
        edit_item(&mut store, &board, &config, "S-1", None, &unsaved, &editor).unwrap_err();

        let edit = ItemEdit {
            points: Some(Some(8)),
            acceptance: Some(None),
            ..ItemEdit::default()
        };
        store.update_item(board.id, "S-1", &edit, None).unwrap();

        // Only an intact notice gets through this editor.
        let notice = "S-1 has changed on the board since you started: points, acceptance. Saving";
        let editor = format!("f() {{ grep -q '{notice}' \"$1\" && : > \"$1\"; }}; f");
        let error =
            edit_item(&mut store, &board, &config, "S-1", None, &unsaved, &editor).unwrap_err();
        assert_eq!(
            error.to_string(),
            "the file is empty, so S-1 stays as it is"
        );
        let item = store.get_item(board.id, "S-1").unwrap().unwrap();
        assert_eq!((item.priority, item.points), (2, Some(8)));
        assert_eq!(std::fs::read_dir(&unsaved).unwrap().count(), 0);
    }

    /// Nobody can tell which fields of a text that is wrong the human has changed, until it is
    /// right.
    #[test]
    fn going_on_keeps_what_only_others_have_changed() {
        let (root, mut store, board) = desk();
        let config = Config::default();
        let unsaved = root.path().join("unsaved");
        let editor = replacing("priority: 2", "priority: high");
        edit_item(&mut store, &board, &config, "S-1", None, &unsaved, &editor).unwrap_err();
        let edit = ItemEdit {
            points: Some(Some(8)),
            labels: Some(vec!["web".to_string()]),
            acceptance: Some(None),
            ..ItemEdit::default()
        };
        store.update_item(board.id, "S-1", &edit, None).unwrap();

        let editor = replacing("priority: high", "priority: 1");
        let edited =
            edit_item(&mut store, &board, &config, "S-1", None, &unsaved, &editor).unwrap();
        let item = edited.item;
        assert_eq!((item.priority, item.points), (1, Some(8)));
        assert_eq!(
            (item.labels, item.acceptance),
            (vec!["web".to_string()], None)
        );
        assert_eq!(item.description.as_deref(), Some("Session expires."));
    }

    /// The line with the Machine is in the text of every edit, also of one about something else.
    #[test]
    fn an_edit_does_not_assign_an_item_to_an_excluded_machine() {
        let (root, mut store, board) = desk();
        let unsaved = root.path().join("unsaved");
        let config: Config = toml::from_str("[machines.vps]\nassign = false\n").unwrap();
        let assign = |store: &mut Store, machine| {
            let keys = ["S-1".to_string()];
            store.assign_items(board.id, &keys, Some(machine)).unwrap();
        };
        assign(&mut store, "air");
        let editor = replacing("machine: air", "machine: vps");
        let error =
            edit_item(&mut store, &board, &config, "S-1", None, &unsaved, &editor).unwrap_err();
        let kept: &Unsaved = error.downcast_ref().expect("unsaved");
        let why = "vps gets no new items: `[machines.vps] assign = false` in config.toml";
        assert!(kept.problem.contains(why), "{}", kept.problem);
        std::fs::remove_file(&kept.path).unwrap();

        assign(&mut store, "vps");
        let editor = replacing("priority: 2", "priority: 1");
        let edited =
            edit_item(&mut store, &board, &config, "S-1", None, &unsaved, &editor).unwrap();
        let item = edited.item;
        assert_eq!((item.priority, item.machine.as_deref()), (1, Some("vps")));
    }

    #[test]
    fn only_a_machine_that_the_human_writes_assigns_an_item_that_was_started_here() {
        let (root, mut store, board) = desk();
        let unsaved = root.path().join("unsaved");
        let config = Config::default();
        connect_to_sample_hub(&mut store);
        store.share_board(board.id, "b_1").unwrap();
        let start = |store: &mut Store| {
            store.move_item(board.id, "S-1", Status::Ready).unwrap();
            let started = store.move_item(board.id, "S-1", Status::InProgress);
            assert_eq!(started.unwrap().machine.as_deref(), Some("mini"));
        };
        let edit = |store: &mut Store, editor: &str| {
            edit_item(store, &board, &config, "S-1", None, &unsaved, editor)
                .map(|edited| edited.item)
        };

        // The editor is still open when the item starts, and the text has no machine.
        let written = replacing("priority: 2", "priority: high\\nmachine: mini");
        edit(&mut store, &written).unwrap_err();
        start(&mut store);
        let assigned = edit(&mut store, &replacing("priority: high", "priority: 1")).unwrap();
        assert_eq!(assigned.machine.as_deref(), Some("mini"));
        assert!(!store.is_started_here(&assigned).unwrap());

        let keys = ["S-1".to_string()];
        store.assign_items(board.id, &keys, None).unwrap();
        start(&mut store);
        let other = edit(&mut store, &replacing("priority: 1", "priority: 3")).unwrap();
        assert_eq!(
            (other.priority, other.machine.as_deref()),
            (3, Some("mini"))
        );
        assert!(store.is_started_here(&other).unwrap());
    }
}
