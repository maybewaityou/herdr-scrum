use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, anyhow};

use crate::cli::{RequirementsArgs, RequirementsCommand};
use crate::commands::context::resolve_board;
use crate::domain::Board;
use crate::service::requirements_dir;
use crate::store::Store;

struct Doc {
    name: String,
    path: PathBuf,
    modified: Option<String>,
    /// True when a sprint's `requirements_path` points at this file.
    linked: bool,
    sprint: Option<String>,
}

pub fn run(args: RequirementsArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    match args.command {
        RequirementsCommand::List(args) => list(args.json, board_arg),
        RequirementsCommand::Show(args) => show(&args.name, args.json, board_arg),
    }
}

fn open_board(board_arg: Option<&str>) -> anyhow::Result<(Store, Board, PathBuf)> {
    let mut store = Store::open_default().context("open scrum database")?;
    let board = resolve_board(&mut store, board_arg)?.board;
    let root = board
        .repo_root
        .as_deref()
        .map(PathBuf::from)
        .filter(|path| path.is_dir())
        .ok_or_else(|| {
            anyhow!(
                "board {} has no repository root; requirements live under docs/requirements/",
                board.slug
            )
        })?;
    Ok((store, board, root))
}

fn docs(store: &Store, board: &Board, root: &Path) -> anyhow::Result<Vec<Doc>> {
    let mut docs: BTreeMap<String, Doc> = BTreeMap::new();

    // Directory scan: keeps documents that predate the DB link working.
    let dir = requirements_dir(root);
    match std::fs::read_dir(&dir) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry?;
                let path = entry.path();
                if !path.is_file() || path.extension().and_then(|e| e.to_str()) != Some("md") {
                    continue;
                }
                let Some(name) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                docs.insert(
                    path.display().to_string(),
                    Doc {
                        name: name.to_string(),
                        modified: modified_at(&entry),
                        path,
                        linked: false,
                        sprint: None,
                    },
                );
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error).with_context(|| format!("read {}", dir.display())),
    }

    // DB-linked documents win, even when they live outside docs/requirements/.
    for sprint in store.list_sprints(board.id)? {
        let Some(path) = sprint.requirements_path.as_deref() else {
            continue;
        };
        let path = PathBuf::from(path);
        let path = if path.is_absolute() {
            path
        } else {
            root.join(path)
        };
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let modified = std::fs::metadata(&path)
            .ok()
            .and_then(|meta| meta.modified().ok())
            .map(chrono::DateTime::<chrono::Utc>::from)
            .map(|at| at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
        docs.insert(
            path.display().to_string(),
            Doc {
                name: name.to_string(),
                path,
                modified,
                linked: true,
                sprint: Some(sprint.name),
            },
        );
    }

    let mut docs: Vec<_> = docs.into_values().collect();
    docs.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(docs)
}

fn modified_at(entry: &std::fs::DirEntry) -> Option<String> {
    entry
        .metadata()
        .ok()
        .and_then(|meta| meta.modified().ok())
        .map(chrono::DateTime::<chrono::Utc>::from)
        .map(|at| at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
}

fn list(json: bool, board_arg: Option<&str>) -> anyhow::Result<()> {
    let (store, board, root) = open_board(board_arg)?;
    let docs = docs(&store, &board, &root)?;

    if json {
        let payload = serde_json::json!({
            "repo_root": root.display().to_string(),
            "requirements": docs.iter().map(|doc| serde_json::json!({
                "name": doc.name,
                "path": doc.path.strip_prefix(&root).unwrap_or(&doc.path).display().to_string(),
                "modified": doc.modified,
                "linked": doc.linked,
                "sprint": doc.sprint,
            })).collect::<Vec<_>>(),
        });
        println!("{}", serde_json::to_string_pretty(&payload)?);
        return Ok(());
    }

    if docs.is_empty() {
        println!(
            "no requirements documents under {}",
            requirements_dir(&root).display()
        );
        return Ok(());
    }
    for doc in docs {
        let modified = doc.modified.as_deref().unwrap_or("-");
        let link = doc
            .sprint
            .as_deref()
            .map(|sprint| format!("linked: {sprint}"))
            .unwrap_or_default();
        println!("{:<32} {:<20} {}", doc.name, modified, link);
    }
    Ok(())
}

fn show(name: &str, json: bool, board_arg: Option<&str>) -> anyhow::Result<()> {
    let (store, board, root) = open_board(board_arg)?;
    let docs = docs(&store, &board, &root)?;
    let doc = docs
        .into_iter()
        .find(|doc| doc.name == name || doc.path.file_name().and_then(|n| n.to_str()) == Some(name))
        .ok_or_else(|| anyhow!("requirements document not found: {name}"))?;
    let content = std::fs::read_to_string(&doc.path)
        .with_context(|| format!("read {}", doc.path.display()))?;

    if json {
        let payload = serde_json::json!({
            "name": doc.name,
            "path": doc.path.strip_prefix(&root).unwrap_or(&doc.path).display().to_string(),
            "content": content,
            "linked": doc.linked,
            "sprint": doc.sprint,
        });
        println!("{}", serde_json::to_string_pretty(&payload)?);
    } else {
        print!("{content}");
    }
    Ok(())
}
