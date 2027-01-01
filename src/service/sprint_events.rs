//! What the Sprint Review and the Retrospective have in common: which sprint
//! they are about, and the document whose writing records them as held.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, anyhow};

use super::whole_file::{behind_links, write_whole_file, write_whole_file_new};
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
/// transaction. `render` runs afterwards, sees those items, and must not change
/// the board. The file is written as a whole through a temporary file beside
/// it; if it cannot be written, the items and the held time go back to what
/// they were. An existing document is kept, and nothing is written on the
/// board, unless `overwrite`.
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
    let created =
        store.create_items_and_record_event_held(sprint.board_id, &items, sprint.id, event)?;
    let content = match render(store) {
        Ok(content) => content,
        Err(error) => {
            undo(store, sprint, event, &created, held_before.as_deref());
            return Err(error);
        }
    };
    match write_document_file(path, &content, overwrite) {
        Ok(Some(())) => Ok(WrittenDocument {
            outcome: DocumentOutcome::Written,
            created,
        }),
        Ok(None) => {
            undo(store, sprint, event, &created, held_before.as_deref());
            Ok(WrittenDocument {
                outcome: DocumentOutcome::Kept,
                created: Vec::new(),
            })
        }
        Err(error) => {
            undo(store, sprint, event, &created, held_before.as_deref());
            Err(error)
        }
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
) {
    let keys: Vec<String> = created.iter().map(|item| item.key.clone()).collect();
    let _ = store.remove_items_and_restore_event_held(
        sprint.board_id,
        &keys,
        sprint.id,
        event,
        held_before,
    );
}

/// Write the document at `path`. `None` when it exists already and `overwrite` is false; a
/// new document is never put over one that appeared meanwhile. A regular file is replaced
/// as a whole through a temporary file beside it. A symbolic link stays, and the file behind
/// it changes; a pipe or device is written through directly, since a rename would replace it
/// and no regular document is lost.
fn write_document_file(path: &Path, contents: &str, overwrite: bool) -> anyhow::Result<Option<()>> {
    let target = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            behind_links(path).with_context(|| format!("write {}", path.display()))?
        }
        _ => path.to_path_buf(),
    };
    let parent = target
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty());
    let created_dirs = parent.map(missing_dirs).unwrap_or_default();
    let result = (|| -> anyhow::Result<Option<()>> {
        if let Some(parent) = parent {
            fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
        }
        let existing = match fs::symlink_metadata(&target) {
            Ok(metadata) if metadata.is_file() => Some(metadata.permissions()),
            Ok(_) => {
                if !overwrite {
                    return Ok(None);
                }
                fs::write(&target, contents)
                    .with_context(|| format!("write {}", path.display()))?;
                return Ok(Some(()));
            }
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Err(error) => {
                return Err(error).with_context(|| format!("write {}", path.display()));
            }
        };
        if !overwrite && existing.is_some() {
            return Ok(None);
        }
        if overwrite {
            write_whole_file(&target, contents, existing)
                .with_context(|| format!("write {}", path.display()))?;
            Ok(Some(()))
        } else if write_whole_file_new(&target, contents)
            .with_context(|| format!("write {}", path.display()))?
        {
            Ok(Some(()))
        } else {
            Ok(None)
        }
    })();
    if !matches!(result, Ok(Some(()))) {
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

    fn held(store: &Store, sprint: &Sprint) -> bool {
        let sprint = store.sprint_by_id(sprint.id).unwrap().unwrap();
        sprint.review_held_at.is_some()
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
