//! What the Sprint Review and the Retrospective have in common: which sprint
//! they are about, and the document whose writing records them as held.

use std::fs::OpenOptions;
use std::io::{ErrorKind, Write};
use std::path::Path;

use anyhow::{Context, anyhow};

use crate::domain::{ScrumEvent, Sprint};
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

/// Write the document of a Sprint Review or Retrospective. That is what holding
/// the event means, so it is recorded and the Facilitator stops reminding.
///
/// `render` may change the board, so it runs only once the file is known to be
/// writable. If it fails, the file is as it was before.
pub fn write_document(
    store: &mut Store,
    sprint: &Sprint,
    event: ScrumEvent,
    path: &Path,
    overwrite: bool,
    render: impl FnOnce(&mut Store) -> anyhow::Result<String>,
) -> anyhow::Result<DocumentOutcome> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    let existed = path.exists();
    let mut options = OpenOptions::new();
    options.write(true);
    if overwrite {
        options.create(true).truncate(false);
    } else {
        options.create_new(true);
    }
    let mut file = match options.open(path) {
        Ok(file) => file,
        Err(error) if !overwrite && error.kind() == ErrorKind::AlreadyExists => {
            return Ok(DocumentOutcome::Kept);
        }
        Err(error) => return Err(error).with_context(|| format!("write {}", path.display())),
    };
    let content = match render(store) {
        Ok(content) => content,
        Err(error) => {
            if !existed {
                let _ = std::fs::remove_file(path);
            }
            return Err(error);
        }
    };
    file.set_len(0)
        .and_then(|()| file.write_all(content.as_bytes()))
        .with_context(|| format!("write {}", path.display()))?;
    store.record_scrum_event_held(sprint.id, event)?;
    Ok(DocumentOutcome::Written)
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
                |_| text.map(str::to_string),
            )
        };

        assert!(write(&mut store, false, Err(anyhow!("no database"))).is_err());
        assert!(!path.exists(), "a failure leaves no empty file behind");
        assert!(!held(&store, &sprint));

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
