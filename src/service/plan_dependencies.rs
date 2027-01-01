//! The dependencies of a sprint plan: resolving the names in it against the plan and the
//! board, and checking them with the rules of `item depend`.

use std::collections::HashSet;

use crate::domain::Board;
use crate::service::planner::{PlannerError, SprintPlan, plan_item_label};
use crate::store::{DependencyRule, PlanDependency, PlanItemRef, Store, dependency_rule};

/// Resolve what the items of a plan wait for, checking them like `item depend` does.
///
/// `depends_on` names an `id` of the plan or the key of an item on the board, also of an
/// item that the plan reuses. A name that is neither, a self-dependency and a cycle reject
/// the whole plan with the item at fault. An edge that the board has already is kept and
/// not added again.
pub fn resolve_plan_dependencies(
    store: &Store,
    board: &Board,
    plan: &SprintPlan,
) -> anyhow::Result<Vec<PlanDependency>> {
    let mut next_new = 0;
    let refs: Vec<PlanItemRef> = plan
        .items
        .iter()
        .map(|item| match &item.existing_key {
            Some(key) => PlanItemRef::Key(key.clone()),
            None => {
                let index = next_new;
                next_new += 1;
                PlanItemRef::New(index)
            }
        })
        .collect();
    let nodes: Vec<String> = plan
        .items
        .iter()
        .enumerate()
        .map(|(index, item)| match &item.existing_key {
            Some(key) => key.clone(),
            None => format!("\0plan-{index}"),
        })
        .collect();

    for (index, item) in plan.items.iter().enumerate() {
        let Some(id) = &item.id else {
            continue;
        };
        if store
            .get_item(board.id, &id.to_ascii_uppercase())?
            .is_some()
        {
            return Err(invalid(format!(
                "{} has id `{id}`, which is already the key of an item on the board",
                plan_item_label(index + 1, item.id.as_deref(), item.existing_key.as_deref())
            )));
        }
    }

    let board_dependencies = store.list_dependencies(board.id)?;
    let mut edges: Vec<(String, String)> = board_dependencies
        .iter()
        .map(|dep| (dep.blocker_key.clone(), dep.blocked_key.clone()))
        .collect();
    let mut seen: HashSet<(String, String)> = edges.iter().cloned().collect();
    let mut resolved = Vec::new();
    for (index, item) in plan.items.iter().enumerate() {
        let blocked = &nodes[index];
        let label = plan_item_label(index + 1, item.id.as_deref(), item.existing_key.as_deref());
        for reference in &item.depends_on {
            let (blocker, blocker_ref) =
                resolve_reference(store, board, plan, &nodes, &refs, reference, &label)?;
            match dependency_rule(&edges, &blocker, blocked) {
                Some(DependencyRule::SelfDependency) => {
                    return Err(invalid(format!("{label} cannot depend on itself")));
                }
                Some(DependencyRule::Cycle) => {
                    return Err(invalid(format!(
                        "{label} depends on `{reference}`, which would create a cycle"
                    )));
                }
                None => {}
            }
            let edge = (blocker, blocked.clone());
            if !seen.insert(edge.clone()) {
                continue;
            }
            edges.push(edge);
            resolved.push(PlanDependency {
                blocked: refs[index].clone(),
                blocker: blocker_ref,
            });
        }
    }
    Ok(resolved)
}

fn resolve_reference(
    store: &Store,
    board: &Board,
    plan: &SprintPlan,
    nodes: &[String],
    refs: &[PlanItemRef],
    reference: &str,
    label: &str,
) -> anyhow::Result<(String, PlanItemRef)> {
    let name = reference.trim();
    if name.is_empty() {
        return Err(invalid(format!("{label} depends on an empty name")));
    }
    if let Some(index) = plan.items.iter().position(|item| {
        item.id
            .as_deref()
            .is_some_and(|id| id.eq_ignore_ascii_case(name))
    }) {
        return Ok((nodes[index].clone(), refs[index].clone()));
    }
    let key = name.to_ascii_uppercase();
    if let Some(index) = plan
        .items
        .iter()
        .position(|item| item.existing_key.as_deref() == Some(key.as_str()))
    {
        return Ok((nodes[index].clone(), refs[index].clone()));
    }
    if let Some(item) = store.get_item(board.id, &key)? {
        return Ok((item.key.clone(), PlanItemRef::Key(item.key)));
    }
    Err(invalid(format!(
        "{label} depends on `{name}`, which is not an id in the plan or the key of an item \
         on the board"
    )))
}

fn invalid(message: String) -> anyhow::Error {
    PlannerError::Parse(message).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::{ItemKind, NewItem};
    use crate::service::parse_plan;
    use crate::store::Store;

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

    fn setup() -> (Store, Board) {
        let mut store = Store::open_in_memory().expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", None)
            .expect("board");
        (store, board)
    }

    #[test]
    fn resolves_plan_ids_existing_keys_and_board_keys() {
        let (mut store, board) = setup();
        let existing = store
            .create_item(board.id, &new_item("existing"), None)
            .expect("existing");
        let other = store
            .create_item(board.id, &new_item("other"), None)
            .expect("other");

        let plan = parse_plan(
            r#"{"items":[
                {"title":"csv","id":"csv"},
                {"title":"button","id":"button","depends_on":["csv","S-2"]},
                {"title":"mail","existing_key":"S-1","depends_on":["csv","button"]},
                {"title":"after","depends_on":["S-1"]}
            ]}"#,
            14,
        )
        .expect("plan");
        let resolved = resolve_plan_dependencies(&store, &board, &plan).expect("dependencies");

        let expected = vec![
            PlanDependency {
                blocked: PlanItemRef::New(1),
                blocker: PlanItemRef::New(0),
            },
            PlanDependency {
                blocked: PlanItemRef::New(1),
                blocker: PlanItemRef::Key(other.key.clone()),
            },
            PlanDependency {
                blocked: PlanItemRef::Key(existing.key.clone()),
                blocker: PlanItemRef::New(0),
            },
            PlanDependency {
                blocked: PlanItemRef::Key(existing.key.clone()),
                blocker: PlanItemRef::New(1),
            },
            PlanDependency {
                blocked: PlanItemRef::New(2),
                blocker: PlanItemRef::Key(existing.key.clone()),
            },
        ];
        assert_eq!(resolved, expected);
    }

    #[test]
    fn refuses_unknown_names_cycles_and_ids_that_are_board_keys() {
        let (mut store, board) = setup();
        let first = store
            .create_item(board.id, &new_item("first"), None)
            .expect("first");
        let second = store
            .create_item(board.id, &new_item("second"), None)
            .expect("second");

        let plan = parse_plan(
            r#"{"items":[{"title":"a","id":"a","depends_on":["ghost","S-1"]}]}"#,
            14,
        )
        .expect("plan");
        let error = format!(
            "{:#}",
            resolve_plan_dependencies(&store, &board, &plan).expect_err("unknown")
        );
        assert!(
            error.contains("item 1") && error.contains("ghost"),
            "{error}"
        );

        let plan = parse_plan(
            r#"{"items":[
                {"title":"a","id":"a","depends_on":["b"]},
                {"title":"b","id":"b","depends_on":["a"]}
            ]}"#,
            14,
        )
        .expect("plan");
        let error = format!(
            "{:#}",
            resolve_plan_dependencies(&store, &board, &plan).expect_err("cycle")
        );
        assert!(
            error.contains("item 2") && error.contains("cycle"),
            "{error}"
        );

        store
            .add_dependency(board.id, &second.key, &first.key)
            .expect("existing dependency");
        let plan = parse_plan(
            &format!(
                r#"{{"items":[{{"title":"again","existing_key":"{}","depends_on":["{}"]}}]}}"#,
                first.key, second.key
            ),
            14,
        )
        .expect("plan");
        let error = format!(
            "{:#}",
            resolve_plan_dependencies(&store, &board, &plan).expect_err("cycle with board")
        );
        assert!(
            error.contains("item 1") && error.contains("cycle"),
            "{error}"
        );

        let plan = parse_plan(
            &format!(
                r#"{{"items":[{{"title":"copy","id":"{}"}}]}}"#,
                first.key.to_ascii_lowercase()
            ),
            14,
        )
        .expect("plan");
        let error = format!(
            "{:#}",
            resolve_plan_dependencies(&store, &board, &plan).expect_err("board key as id")
        );
        assert!(
            error.contains("item 1") && error.contains("already the key of an item on the board"),
            "{error}"
        );
    }

    #[test]
    fn an_existing_dependency_is_kept_and_only_new_ones_are_returned() {
        let (mut store, board) = setup();
        let blocker = store
            .create_item(board.id, &new_item("blocker"), None)
            .expect("blocker");
        let reused = store
            .create_item(board.id, &new_item("reused"), None)
            .expect("reused");
        let fresh = store
            .create_item(board.id, &new_item("fresh"), None)
            .expect("fresh");
        store
            .add_dependency(board.id, &reused.key, &blocker.key)
            .expect("existing dependency");

        let plan = parse_plan(
            &format!(
                r#"{{"items":[
                    {{"title":"fresh","existing_key":"{}"}},
                    {{"title":"reused","existing_key":"{}","depends_on":["{}","{}"]}}
                ]}}"#,
                fresh.key, reused.key, blocker.key, fresh.key
            ),
            14,
        )
        .expect("plan");
        let resolved = resolve_plan_dependencies(&store, &board, &plan).expect("dependencies");
        assert_eq!(
            resolved,
            vec![PlanDependency {
                blocked: PlanItemRef::Key(reused.key.clone()),
                blocker: PlanItemRef::Key(fresh.key.clone()),
            }]
        );
    }
}
