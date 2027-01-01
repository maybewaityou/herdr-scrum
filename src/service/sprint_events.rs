//! What the Sprint Review and the Retrospective have in common: which sprint
//! they are about, and the document whose writing records them as held.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, anyhow};

use super::whole_file::{PreparedFile, behind_links, prepare_whole_file};
use crate::domain::{Item, NewItem, ScrumEvent, Sprint};
use crate::store::Store;

/// The sprint called `name`, else the active one, else the last closed one.
pub fn event_sprint(store: &Store, board_id: i64, name: Option<&str>) -> anyhow::Result<Sprint> {
    if let Some(name) = name {
        return store
            .sprint_by_name(board_id, name)?
            .ok_or_else(|| anyhow!("sprint not found: {name}"));
    }
    if let Some(sprint) = store.current_sprint(board_id)? {
        return Ok(sprint);
    }
    store
        .last_closed_sprint(board_id)?
        .ok_or_else(|| anyhow!("no active or closed sprint on this board"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentOutcome {
    Written,
    /// There was a document already. It is unchanged, nothing was rendered and
    /// the event was not recorded as held.
    Kept,
}

/// What writing a document wrote on the board.
#[derive(Debug, Clone)]
pub struct WrittenDocument {
    pub outcome: DocumentOutcome,
    /// The items that the document put into the Product Backlog.
    pub created: Vec<Item>,
}

/// Write the document of a Sprint Review or Retrospective. That is what holding
/// the event means, so it is recorded and the Facilitator stops reminding.
///
/// `items` go into the Product Backlog together with the held time, in one
/// transaction. Before that transaction commits, `render` runs, sees those items,
/// and must not change the board; the whole document is then written into a
/// temporary file beside its target. Only renaming that file into place remains
/// afterwards. So a document that cannot be written leaves the board untouched,
/// and only a failure of the final rename or direct write needs to put back what
/// the board recorded; if that cannot be undone either, the error says both
/// reasons and what stayed on the board. An existing document is kept, and
/// nothing is written on the board, unless `overwrite`.
pub fn write_document(
    store: &mut Store,
    sprint: &Sprint,
    event: ScrumEvent,
    path: &Path,
    overwrite: bool,
    items: Vec<NewItem>,
    render: impl FnOnce(&Store) -> anyhow::Result<String>,
) -> anyhow::Result<WrittenDocument> {
    if !overwrite && fs::symlink_metadata(path).is_ok() {
        return Ok(WrittenDocument {
            outcome: DocumentOutcome::Kept,
            created: Vec::new(),
        });
    }
    let current = store
        .sprint_by_id(sprint.id)?
        .ok_or_else(|| anyhow!("sprint not found: {}", sprint.name))?;
    let held_before = match event {
        ScrumEvent::SprintReview => current.review_held_at,
        ScrumEvent::Retrospective => current.retro_held_at,
    };
    let (created, prepared) = store.prepare_items_and_record_event_held(
        sprint.board_id,
        &items,
        sprint.id,
        event,
        |store| -> anyhow::Result<Option<PreparedDocument>> {
            let content = render(store)?;
            prepare_document(path, &content, overwrite)
        },
    )?;
    let Some(prepared) = prepared else {
        return Ok(WrittenDocument {
            outcome: DocumentOutcome::Kept,
            created: Vec::new(),
        });
    };
    match prepared {
        PreparedDocument::Staged(staged) => match staged
            .persist()
            .with_context(|| format!("write {}", path.display()))
        {
            Ok(true) => Ok(WrittenDocument {
                outcome: DocumentOutcome::Written,
                created,
            }),
            Ok(false) => {
                let original = anyhow!("{} appeared meanwhile and was kept", path.display());
                match undo(store, sprint, event, &created, held_before.as_deref()) {
                    Ok(()) => Ok(WrittenDocument {
                        outcome: DocumentOutcome::Kept,
                        created: Vec::new(),
                    }),
                    Err(undo_error) => {
                        Err(undo_failed(sprint, event, &created, original, undo_error))
                    }
                }
            }
            Err(error) => Err(undo_or_report_failure(
                store,
                sprint,
                event,
                &created,
                held_before.as_deref(),
                error,
            )),
        },
        PreparedDocument::Direct(direct) => match direct.write(path) {
            Ok(()) => Ok(WrittenDocument {
                outcome: DocumentOutcome::Written,
                created,
            }),
            Err(error) => Err(undo_or_report_failure(
                store,
                sprint,
                event,
                &created,
                held_before.as_deref(),
                error,
            )),
        },
    }
}

/// Put back what writing the document changed on the board: the items it created, and when the
/// event was held before.
fn undo(
    store: &mut Store,
    sprint: &Sprint,
    event: ScrumEvent,
    created: &[Item],
    held_before: Option<&str>,
) -> anyhow::Result<()> {
    let keys: Vec<String> = created.iter().map(|item| item.key.clone()).collect();
    store.remove_items_and_restore_event_held(
        sprint.board_id,
        &keys,
        sprint.id,
        event,
        held_before,
    )?;
    Ok(())
}

/// Undo the board changes after the document could not be finished, and return the original
/// error when that works; otherwise an error that names both reasons and what stayed behind.
fn undo_or_report_failure(
    store: &mut Store,
    sprint: &Sprint,
    event: ScrumEvent,
    created: &[Item],
    held_before: Option<&str>,
    original: anyhow::Error,
) -> anyhow::Error {
    match undo(store, sprint, event, created, held_before) {
        Ok(()) => original,
        Err(undo_error) => undo_failed(sprint, event, created, original, undo_error),
    }
}

fn undo_failed(
    sprint: &Sprint,
    event: ScrumEvent,
    created: &[Item],
    original: anyhow::Error,
    undo_error: anyhow::Error,
) -> anyhow::Error {
    let event = match event {
        ScrumEvent::SprintReview => "Sprint Review",
        ScrumEvent::Retrospective => "Retrospective",
    };
    let mut left = vec![format!(
        "the {event} of sprint {} is recorded as held",
        sprint.name
    )];
    if created.len() == 1 {
        let item = &created[0];
        left.push(format!(
            "item {} \"{}\" stays in the Product Backlog",
            item.key, item.title
        ));
    } else if !created.is_empty() {
        let items: Vec<String> = created
            .iter()
            .map(|item| format!("{} \"{}\"", item.key, item.title))
            .collect();
        left.push(format!(
            "items {} stay in the Product Backlog",
            items.join(", ")
        ));
    }
    anyhow!(
        "{original:#}; could not undo the changes on the board: {undo_error:#}; left on the board: {}",
        left.join(", and ")
    )
}

/// What preparing the document left to do once the board changes are committed.
enum PreparedDocument {
    /// A regular target whose contents are complete in a temporary file beside it.
    Staged(StagedDocument),
    /// A pipe, device or other non-regular target, written through directly.
    Direct(DirectDocument),
}

struct StagedDocument {
    target: PathBuf,
    file: Option<PreparedFile>,
    overwrite: bool,
    /// The directories that making the target's directory created.
    created_dirs: Vec<PathBuf>,
}

impl StagedDocument {
    /// Publish the file. Returns whether it was written; `false` when one appeared meanwhile
    /// and `overwrite` is false.
    fn persist(mut self) -> anyhow::Result<bool> {
        let file = self.file.take().expect("prepared once");
        let written = if self.overwrite {
            file.persist(&self.target).map(|()| true)
        } else {
            file.persist_new(&self.target)
        };
        if matches!(written, Ok(true)) {
            self.created_dirs.clear();
        }
        Ok(written?)
    }
}

impl Drop for StagedDocument {
    fn drop(&mut self) {
        remove_created_dirs(std::mem::take(&mut self.created_dirs));
    }
}

struct DirectDocument {
    target: PathBuf,
    contents: String,
    created_dirs: Vec<PathBuf>,
}

impl DirectDocument {
    fn write(mut self, path: &Path) -> anyhow::Result<()> {
        let result = fs::write(&self.target, &self.contents)
            .with_context(|| format!("write {}", path.display()));
        if result.is_ok() {
            self.created_dirs.clear();
        }
        result
    }
}

impl Drop for DirectDocument {
    fn drop(&mut self) {
        remove_created_dirs(std::mem::take(&mut self.created_dirs));
    }
}

/// Prepare the document at `path`: a regular file (or a new one) is written whole into a
/// temporary file beside its target and only waits to be renamed; a pipe or device is written
/// through directly after the commit, since a rename would replace it and no regular document
/// is lost. `None` when a document exists already and `overwrite` is false; a new document is
/// never put over one that appears meanwhile. A symbolic link stays, and the file behind it
/// changes.
fn prepare_document(
    path: &Path,
    contents: &str,
    overwrite: bool,
) -> anyhow::Result<Option<PreparedDocument>> {
    let target = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            behind_links(path).with_context(|| format!("write {}", path.display()))?
        }
        _ => path.to_path_buf(),
    };
    let parent = target
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(Path::to_path_buf);
    let mut created_dirs = parent.as_deref().map(missing_dirs).unwrap_or_default();
    let result = (|| -> anyhow::Result<Option<PreparedDocument>> {
        if let Some(parent) = &parent {
            fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
        }
        let existing = match fs::symlink_metadata(&target) {
            Ok(metadata) if metadata.is_file() => Some(metadata.permissions()),
            Ok(_) => {
                if !overwrite {
                    return Ok(None);
                }
                return Ok(Some(PreparedDocument::Direct(DirectDocument {
                    target,
                    contents: contents.to_string(),
                    created_dirs: std::mem::take(&mut created_dirs),
                })));
            }
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Err(error) => {
                return Err(error).with_context(|| format!("write {}", path.display()));
            }
        };
        if !overwrite && existing.is_some() {
            return Ok(None);
        }
        let permissions = if overwrite { existing } else { None };
        let file = prepare_whole_file(&target, contents, permissions)
            .with_context(|| format!("write {}", path.display()))?;
        Ok(Some(PreparedDocument::Staged(StagedDocument {
            target,
            file: Some(file),
            overwrite,
            created_dirs: std::mem::take(&mut created_dirs),
        })))
    })();
    if matches!(result, Err(_) | Ok(None)) {
        remove_created_dirs(created_dirs);
    }
    result
}

/// The directories that making `dir` would create, deepest first.
fn missing_dirs(dir: &Path) -> Vec<PathBuf> {
    let mut missing = Vec::new();
    let mut at = Some(dir);
    while let Some(path) = at {
        if path.exists() {
            break;
        }
        missing.push(path.to_path_buf());
        at = path.parent();
    }
    missing
}

fn remove_created_dirs(created: Vec<PathBuf>) {
    for dir in created {
        let _ = fs::remove_dir(dir);
    }
}

/// A file name for the sprint: ASCII letters, digits and the `extra` characters
/// stay, everything else becomes a dash.
pub(super) fn file_stem(name: &str, extra: &[char]) -> String {
    let stem: String = name
        .trim()
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || extra.contains(&character) {
                character
            } else {
                '-'
            }
        })
        .collect();
    let stem = stem.trim_matches(['-', '.']).to_string();
    if stem.is_empty() {
        "sprint".to_string()
    } else {
        stem
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::ItemKind;
    use crate::store::{ItemFilter, SprintFilter};

    fn held(store: &Store, sprint: &Sprint) -> bool {
        let sprint = store.sprint_by_id(sprint.id).unwrap().unwrap();
        sprint.review_held_at.is_some()
    }

    fn new_item(title: &str) -> NewItem {
        NewItem {
            kind: ItemKind::Improvement,
            title: title.to_string(),
            description: None,
            acceptance: None,
            priority: 2,
            points: None,
            difficulty: None,
            labels: Vec::new(),
            external_ref: Some("retro:s1".to_string()),
            workspace_id: None,
            pane_id: None,
            tab_id: None,
            agent_name: None,
            due_on: None,
            estimate_minutes: None,
            spent_minutes: None,
            goal_item: false,
            machine: None,
        }
    }

    fn backlog(store: &Store, board_id: i64) -> Vec<Item> {
        store
            .list_items(
                board_id,
                ItemFilter {
                    status: None,
                    sprint: SprintFilter::All,
                    include_archived: true,
                },
            )
            .unwrap()
    }

    #[test]
    fn a_document_that_cannot_be_written_leaves_no_items_behind() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", None).unwrap();
        let sprint = store.start_sprint(board.id, "s1", 7, None).unwrap();
        // Its name leaves no room for the temporary file beside it.
        let path = dir.path().join(format!("{}.md", "a".repeat(246)));
        let write = |store: &mut Store, render: fn() -> anyhow::Result<String>| {
            write_document(
                store,
                &sprint,
                ScrumEvent::Retrospective,
                &path,
                true,
                vec![new_item("Write more tests")],
                move |_| render(),
            )
        };

        let error = write(&mut store, || Ok("content".to_string())).unwrap_err();
        assert!(format!("{error:#}").contains("write"), "{error:#}");
        assert!(!path.exists());
        assert!(backlog(&store, board.id).is_empty());
        let current = store.sprint_by_id(sprint.id).unwrap().unwrap();
        assert!(current.retro_held_at.is_none());

        let error = write(&mut store, || Err(anyhow!("no database"))).unwrap_err();
        assert!(error.to_string().contains("no database"), "{error:#}");
        assert!(backlog(&store, board.id).is_empty());
        let current = store.sprint_by_id(sprint.id).unwrap().unwrap();
        assert!(current.retro_held_at.is_none());

        // A document that is kept adds nothing either.
        let existing = dir.path().join("existing.md");
        fs::write(&existing, "by hand").unwrap();
        let written = write_document(
            &mut store,
            &sprint,
            ScrumEvent::Retrospective,
            &existing,
            false,
            vec![new_item("Write more tests")],
            |_| Err(anyhow!("must not render")),
        )
        .unwrap();
        assert_eq!(written.outcome, DocumentOutcome::Kept);
        assert_eq!(fs::read_to_string(&existing).unwrap(), "by hand");
        assert!(backlog(&store, board.id).is_empty());
        let current = store.sprint_by_id(sprint.id).unwrap().unwrap();
        assert!(current.retro_held_at.is_none());
    }

    #[test]
    fn a_failure_after_the_commit_undoes_the_board_and_keeps_what_was_held() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("scrum.db");
        let mut store = Store::open(&db).expect("store");
        let board = store.get_or_create_board("demo", "Demo", None).unwrap();
        let sprint = store.start_sprint(board.id, "s1", 7, None).unwrap();
        let earlier = "2026-12-01T00:00:00Z";
        rusqlite::Connection::open(&db)
            .unwrap()
            .execute(
                "UPDATE sprint SET retro_held_at = ?1 WHERE id = ?2",
                rusqlite::params![earlier, sprint.id],
            )
            .unwrap();
        // A directory cannot be written as the document, so the write fails after the commit.
        let path = dir.path().join("retro-dir");
        fs::create_dir(&path).unwrap();

        let error = write_document(
            &mut store,
            &sprint,
            ScrumEvent::Retrospective,
            &path,
            true,
            vec![new_item("Write more tests")],
            |_| Ok("content".to_string()),
        )
        .unwrap_err();
        let message = format!("{error:#}");
        assert!(message.contains("write"), "{message}");
        assert!(!message.contains("could not undo"), "{message}");
        assert!(!message.contains("left on the board"), "{message}");
        assert!(backlog(&store, board.id).is_empty());
        let current = store.sprint_by_id(sprint.id).unwrap().unwrap();
        assert_eq!(current.retro_held_at.as_deref(), Some(earlier));
        assert!(path.is_dir());
    }

    #[test]
    fn a_failed_undo_reports_both_reasons_and_what_stayed_on_the_board() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("scrum.db");
        let mut store = Store::open(&db).expect("store");
        let board = store.get_or_create_board("demo", "Demo", None).unwrap();
        let sprint = store.start_sprint(board.id, "s1", 7, None).unwrap();
        let path = dir.path().join("retro-dir");
        fs::create_dir(&path).unwrap();
        rusqlite::Connection::open(&db)
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER refuse_undo BEFORE DELETE ON item
                 WHEN OLD.external_ref LIKE 'retro:%'
                 BEGIN SELECT RAISE(ABORT, 'undo refused'); END",
            )
            .unwrap();

        let error = write_document(
            &mut store,
            &sprint,
            ScrumEvent::Retrospective,
            &path,
            true,
            vec![new_item("Write more tests")],
            |_| Ok("content".to_string()),
        )
        .unwrap_err();
        let message = format!("{error:#}");
        assert!(message.contains("write"), "{message}");
        assert!(message.contains("undo refused"), "{message}");
        assert!(message.contains("S-1"), "{message}");
        assert!(message.contains("Write more tests"), "{message}");
        assert!(message.contains("recorded as held"), "{message}");
        assert!(message.contains("Retrospective of sprint s1"), "{message}");
        assert!(message.contains("Product Backlog"), "{message}");

        let items = backlog(&store, board.id);
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(
            (items[0].key.as_str(), items[0].title.as_str()),
            ("S-1", "Write more tests")
        );
        let current = store.sprint_by_id(sprint.id).unwrap().unwrap();
        assert!(current.retro_held_at.is_some());
    }

    #[test]
    fn only_a_written_document_records_the_event() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("docs/review/s1.md");
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", None).unwrap();
        let sprint = store.start_sprint(board.id, "s1", 7, None).unwrap();
        let write = |store: &mut Store, overwrite, text: anyhow::Result<&str>| {
            write_document(
                store,
                &sprint,
                ScrumEvent::SprintReview,
                &path,
                overwrite,
                Vec::new(),
                |_| text.map(str::to_string),
            )
            .map(|written| written.outcome)
        };

        assert!(write(&mut store, false, Err(anyhow!("no database"))).is_err());
        assert!(!path.exists(), "a failure leaves no empty file behind");
        assert!(!held(&store, &sprint));

        std::fs::create_dir_all(path.parent().unwrap()).expect("docs");
        std::fs::write(&path, "written by hand, and longer").expect("file");
        assert_eq!(
            write(&mut store, false, Err(anyhow!("must not render"))).unwrap(),
            DocumentOutcome::Kept
        );
        assert!(write(&mut store, true, Err(anyhow!("no database"))).is_err());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "written by hand, and longer"
        );
        assert!(!held(&store, &sprint));

        assert_eq!(
            write(&mut store, true, Ok("generated")).unwrap(),
            DocumentOutcome::Written
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "generated");
        assert!(held(&store, &sprint));
    }

    #[test]
    fn file_names_have_no_spaces_and_slashes() {
        assert_eq!(file_stem("sprint/2026 12", &['-', '_']), "sprint-2026-12");
        assert_eq!(file_stem("v1.2", &['-', '_']), "v1-2");
        assert_eq!(file_stem("v1.2", &['-', '_', '.']), "v1.2");
        assert_eq!(file_stem("冲刺", &['-', '_']), "sprint");
    }
}
