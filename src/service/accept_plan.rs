//! Accepting a sprint plan: saving its requirements document and writing the sprint,
//! items, dependencies, Sprint Goal items and document link together.

use std::path::{Path, PathBuf};

use crate::domain::{Board, Item, Sprint};
use crate::store::{SprintPlanWrite, Store};

use super::plan_dependencies::resolve_plan_dependencies;
use super::planner::{SprintPlan, requirements_dir, save_requirements_doc};

/// Whether a plan starts a sprint of its own or adds to the active one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanTarget {
    New,
    Append,
}

/// What accepting a plan wrote.
#[derive(Debug)]
pub struct AcceptedPlan {
    pub sprint: Sprint,
    pub created: Vec<Item>,
    pub reused: Vec<Item>,
    /// The requirements document as commands show it, relative to the repository root.
    pub requirements_path: Option<String>,
}

/// Accept a sprint plan: save its requirements document under `document_root` when that
/// and the document are given, then write the sprint, its new items, its reused items,
/// its Sprint Goal items and the link to the document in one transaction.
///
/// If writing the document fails, the directories that had to be made for it are removed
/// again, as long as they are empty. If writing the board fails, no sprint, item, goal
/// mark or document link stays, and the document that was just written is removed again,
/// together with the directories that had to be made for it.
pub fn accept_plan(
    store: &mut Store,
    board: &Board,
    plan: &SprintPlan,
    target: PlanTarget,
    name: &str,
    document_root: Option<&Path>,
) -> anyhow::Result<AcceptedPlan> {
    let dependencies = resolve_plan_dependencies(store, board, plan)?;
    let written: Option<(PathBuf, PathBuf, Vec<PathBuf>)> =
        match (document_root, plan.requirements.as_deref()) {
            (Some(root), Some(document)) => {
                let created = missing_dirs(&requirements_dir(root));
                match save_requirements_doc(root, name, document) {
                    Ok(path) => Some((root.to_path_buf(), path, created)),
                    Err(error) => {
                        remove_created_dirs(created);
                        return Err(error.into());
                    }
                }
            }
            _ => None,
        };
    let requirements_path = written.as_ref().map(|(root, path, _)| {
        path.strip_prefix(root)
            .unwrap_or(path)
            .display()
            .to_string()
    });
    let new_items = plan.new_items();
    let reused = plan.reused_items();
    let goal_keys: Vec<String> = plan
        .items
        .iter()
        .filter(|item| item.goal_item)
        .filter_map(|item| item.existing_key.clone())
        .collect();
    let write = SprintPlanWrite {
        board_id: board.id,
        append: target == PlanTarget::Append,
        name,
        days: plan.days,
        goal: plan.goal.as_deref(),
        items: &new_items,
        reused: &reused,
        dependencies: &dependencies,
        goal_keys: &goal_keys,
        requirements_path: requirements_path.as_deref(),
    };
    match store.write_sprint_plan(&write) {
        Ok((sprint, created, reused)) => Ok(AcceptedPlan {
            sprint,
            created,
            reused,
            requirements_path,
        }),
        Err(error) => {
            if let Some((_, path, created)) = written {
                let _ = std::fs::remove_file(path);
                remove_created_dirs(created);
            }
            Err(error.into())
        }
    }
}

/// Remove the directories that had to be made for a requirements document, deepest first.
/// Ones that are not empty any more stay, and so do those that were there before.
fn remove_created_dirs(created: Vec<PathBuf>) {
    for dir in created {
        let _ = std::fs::remove_dir(dir);
    }
}

/// The directories that saving a requirements document under `dir` would make,
/// deepest first: `dir` itself and those of its parents that are not there yet.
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

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::{ItemKind, NewItem};
    use crate::store::{ItemFilter, SprintFilter, Store, StoreError};

    fn new_item(title: &str) -> NewItem {
        NewItem {
            kind: ItemKind::Task,
            title: title.to_string(),
            description: None,
            acceptance: None,
            priority: 3,
            points: Some(1),
            difficulty: None,
            labels: Vec::new(),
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
        }
    }

    #[test]
    fn a_plan_whose_writes_fail_leaves_no_sprint_item_or_document() {
        let repo = tempfile::tempdir().expect("repo");
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("scrum.db");
        let mut store = Store::open(&path).expect("store");
        let root = repo.path();
        let board = store
            .get_or_create_board("demo", "Demo", Some(root))
            .expect("board");
        store
            .create_item(board.id, &new_item("reuse"), None)
            .expect("item");
        rusqlite::Connection::open(&path)
            .expect("database")
            .execute_batch(
                "CREATE TRIGGER refuse_goal BEFORE UPDATE OF goal_item ON item
                 BEGIN SELECT RAISE(ABORT, 'goal refused'); END",
            )
            .expect("trigger");
        let plan = crate::service::parse_plan(
            r##"{"goal":"ship","days":7,"requirements":"# Spec","items":[
                {"title":"fresh"},
                {"title":"reuse","existing_key":"S-1","goal_item":true}
            ]}"##,
            14,
        )
        .expect("plan");

        let error = accept_plan(
            &mut store,
            &board,
            &plan,
            PlanTarget::New,
            "sprint-test",
            Some(root),
        )
        .expect_err("refused");

        assert!(error.downcast_ref::<StoreError>().is_some(), "{error:#}");
        assert!(store.current_sprint(board.id).expect("sprint").is_none());
        let items = store
            .list_items(
                board.id,
                ItemFilter {
                    status: None,
                    sprint: SprintFilter::All,
                    include_archived: false,
                },
            )
            .expect("items");
        assert_eq!(items.len(), 1);
        assert!(!items[0].goal_item);
        assert_eq!(items[0].sprint_id, None);
        let document = repo.path().join("docs/requirements/sprint-test.md");
        assert!(!document.exists(), "the written document is removed again");
        assert!(
            !repo.path().join("docs/requirements").exists(),
            "the directory made for it is removed again"
        );
        assert!(
            !repo.path().join("docs").exists(),
            "the directory made for it is removed again"
        );
    }

    #[test]
    fn a_plan_with_a_bad_dependency_writes_nothing_at_all() {
        let repo = tempfile::tempdir().expect("repo");
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("scrum.db");
        let mut store = Store::open(&path).expect("store");
        let root = repo.path();
        let board = store
            .get_or_create_board("demo", "Demo", Some(root))
            .expect("board");
        let plan = crate::service::parse_plan(
            r##"{"goal":"ship","days":7,"requirements":"# Spec","items":[
                {"title":"one","id":"a","depends_on":["b"]},
                {"title":"two","id":"b","depends_on":["a"]}
            ]}"##,
            14,
        )
        .expect("plan");

        let error = accept_plan(
            &mut store,
            &board,
            &plan,
            PlanTarget::New,
            "sprint-test",
            Some(root),
        )
        .expect_err("cycle");

        assert!(format!("{error:#}").contains("cycle"), "{error:#}");
        assert!(format!("{error:#}").contains("item 2"), "{error:#}");
        assert!(store.current_sprint(board.id).expect("sprint").is_none());
        let items = store
            .list_items(
                board.id,
                ItemFilter {
                    status: None,
                    sprint: SprintFilter::All,
                    include_archived: false,
                },
            )
            .expect("items");
        assert!(items.is_empty());
        assert!(!repo.path().join("docs").exists());
    }

    #[test]
    fn a_document_that_cannot_be_written_leaves_no_directory_it_made() {
        let plan = crate::service::parse_plan(
            r##"{"goal":"ship","days":7,"requirements":"# Spec","items":[{"title":"fresh"}]}"##,
            14,
        )
        .expect("plan");
        // A name whose file name does not fit in the file system: the directories are made
        // before the file is written.
        let name = "s".repeat(300);
        for preexisting in [&[][..], &["docs"][..], &["docs", "docs/requirements"][..]] {
            let repo = tempfile::tempdir().expect("repo");
            let mut store = Store::open_in_memory().expect("store");
            let board = store
                .get_or_create_board("demo", "Demo", Some(repo.path()))
                .expect("board");
            for dir in preexisting {
                std::fs::create_dir_all(repo.path().join(dir)).expect("existing directory");
            }

            let error = accept_plan(
                &mut store,
                &board,
                &plan,
                PlanTarget::New,
                &name,
                Some(repo.path()),
            )
            .expect_err("the document cannot be written");

            assert!(error.to_string().contains("requirements"), "{error:#}");
            for dir in ["docs", "docs/requirements"] {
                assert_eq!(
                    repo.path().join(dir).exists(),
                    preexisting.contains(&dir),
                    "{dir} with {preexisting:?}"
                );
            }
        }
    }
}
