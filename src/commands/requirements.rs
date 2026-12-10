use std::path::{Path, PathBuf};

use anyhow::{Context, anyhow};

use crate::cli::{RequirementsArgs, RequirementsCommand};
use crate::commands::context::resolve_board;
use crate::service::requirements_dir;
use crate::store::Store;

struct Doc {
    name: String,
    path: PathBuf,
    modified: Option<String>,
}

pub fn run(args: RequirementsArgs, board_arg: Option<&str>) -> anyhow::Result<()> {
    match args.command {
        RequirementsCommand::List(args) => list(args.json, board_arg),
        RequirementsCommand::Show(args) => show(&args.name, args.json, board_arg),
    }
}

fn repo_root(board_arg: Option<&str>) -> anyhow::Result<(Store, PathBuf)> {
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
    Ok((store, root))
}

fn docs(root: &Path) -> anyhow::Result<Vec<Doc>> {
    let dir = requirements_dir(root);
    let mut docs = Vec::new();
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(docs),
        Err(error) => return Err(error).with_context(|| format!("read {}", dir.display())),
    };
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if !path.is_file() || path.extension().and_then(|e| e.to_str()) != Some("md") {
            continue;
        }
        let Some(name) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let modified = entry
            .metadata()
            .ok()
            .and_then(|meta| meta.modified().ok())
            .map(chrono::DateTime::<chrono::Utc>::from)
            .map(|at| at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
        docs.push(Doc {
            name: name.to_string(),
            path,
            modified,
        });
    }
    docs.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(docs)
}

fn list(json: bool, board_arg: Option<&str>) -> anyhow::Result<()> {
    let (_store, root) = repo_root(board_arg)?;
    let docs = docs(&root)?;

    if json {
        let payload = serde_json::json!({
            "repo_root": root.display().to_string(),
            "requirements": docs.iter().map(|doc| serde_json::json!({
                "name": doc.name,
                "path": doc.path.strip_prefix(&root).unwrap_or(&doc.path).display().to_string(),
                "modified": doc.modified,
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
        println!("{:<32} {}", doc.name, modified);
    }
    Ok(())
}

fn show(name: &str, json: bool, board_arg: Option<&str>) -> anyhow::Result<()> {
    let (_store, root) = repo_root(board_arg)?;
    let docs = docs(&root)?;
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
        });
        println!("{}", serde_json::to_string_pretty(&payload)?);
    } else {
        print!("{content}");
    }
    Ok(())
}
