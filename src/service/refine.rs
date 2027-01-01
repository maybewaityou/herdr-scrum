//! Backlog refinement with the headless planner backend.
//!
//! `item refine` asks the planner (read-only, no tools) to complete an item's
//! acceptance criteria and estimate and to propose a split; a human confirms
//! before anything is written. `item estimate` asks several independent
//! sessions for an estimate so the spread is visible before a human picks the
//! number.

use std::path::Path;
use std::str::FromStr;

use anyhow::{Context, anyhow};
use serde::{Deserialize, Serialize};

use crate::config::{DorConfig, SprintPlannerConfig};
use crate::domain::{Board, Difficulty, Item, ItemKind, NewItem};
use crate::store::{ItemEdit, Store};

use super::planner::{DIFFICULTY_RULES, PlannerError, extract_json, new_session_id, run_turn};

pub const REFINE_REQUEST: &str =
    "Refine the item now. Reply with ONLY the JSON object described in the instructions.";
pub const ESTIMATE_REQUEST: &str =
    "Estimate the item now. Reply with ONLY the JSON object described in the instructions.";

const MAX_SPLIT: usize = 8;
const MAX_TEXT_CHARS: usize = 4000;

/// One child item proposed by a split.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SplitItem {
    pub title: String,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub points: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub difficulty: Option<Difficulty>,
    #[serde(default)]
    pub acceptance: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}

/// The planner's proposal for one item.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Refinement {
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub acceptance: Option<String>,
    #[serde(default)]
    pub points: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub difficulty: Option<Difficulty>,
    #[serde(default)]
    pub split: Vec<SplitItem>,
    #[serde(default)]
    pub notes: Option<String>,
}

fn item_context(item: &Item) -> String {
    let points = item
        .points
        .map(|points| points.to_string())
        .unwrap_or_else(|| "(none)".to_string());
    format!(
        "Key: {key}\nKind: {kind}\nPriority: P{priority}\nPoints: {points}\nTitle: {title}\n\n\
         Description:\n{description}\n\nAcceptance criteria:\n{acceptance}\n",
        key = item.key,
        kind = item.kind,
        priority = item.priority,
        title = item.title,
        description = item.description.as_deref().unwrap_or("(none)"),
        acceptance = item.acceptance.as_deref().unwrap_or("(none)"),
    )
}

pub fn refine_system_prompt(
    board: &Board,
    item: &Item,
    dor: &DorConfig,
    product_goal: Option<&str>,
) -> String {
    let mut prompt = format!(
        "You refine one Product Backlog item for herdr-scrum, a Scrum board for coding-agent work.\n\
         Board: {board}\nRepository: {repo}\n",
        board = board.name,
        repo = board.repo_root.as_deref().unwrap_or("(unknown)"),
    );
    if let Some(goal) = product_goal {
        prompt.push_str(&format!("Product Goal: {goal}\n"));
    }
    prompt.push_str("\n## Item\n");
    // Not in `item_context`: whoever only estimates the points is not to go by it.
    let difficulty = item.difficulty.map_or("(none)", Difficulty::as_str);
    prompt.push_str(&format!("Difficulty: {difficulty}\n"));
    prompt.push_str(&item_context(item));
    prompt.push_str(
        "\n## Task\n\
         Make the item ready for a sprint. You are read-only: do not write code or files.\n\
         - Write concrete, testable acceptance criteria: a short Markdown list with one `- ` item per\n\
         \x20 criterion, because a reviewer judges every list item on its own.\n\
         - Estimate story points on the Fibonacci scale (1, 2, 3, 5, 8, 13).\n\
         - If the item is too large for one coding-agent session, propose a split into\n\
           smaller items that are each independently valuable; otherwise leave `split` empty.\n\
         - Only fill `description` when the current one is missing or unclear.\n",
    );
    if let Some(max) = dor.max_points {
        prompt.push_str(&format!(
            "- The Definition of Ready caps items at {max} points: split anything larger.\n"
        ));
    }
    prompt.push_str("\n## Difficulty\n");
    prompt.push_str(DIFFICULTY_RULES);
    prompt.push_str(
        r#"
Reply with ONLY this JSON object. No markdown fences, no prose:
{
  "description": "optional improved description or null",
  "acceptance": "- criterion one\n- criterion two",
  "points": 3,
  "difficulty": "easy|medium|hard",
  "split": [
    { "title": "short imperative title", "kind": "story|task|bug|infra|spike", "points": 2,
      "difficulty": "easy|medium|hard", "acceptance": "- criterion one\n- criterion two", "description": "..." }
  ],
  "notes": "one or two sentences on risks or open questions"
}"#,
    );
    prompt
}

pub fn estimate_system_prompt(board: &Board, item: &Item) -> String {
    format!(
        "You estimate one Product Backlog item for herdr-scrum. Board: {board}.\n\
         Work independently; other estimators will not see your answer.\n\n## Item\n{context}\n\
         Estimate the relative size in story points on the Fibonacci scale (1, 2, 3, 5, 8, 13, 21).\n\
         Reply with ONLY this JSON object, no prose:\n\
         {{\"points\": 3, \"rationale\": \"one sentence\"}}",
        board = board.name,
        context = item_context(item),
    )
}

fn clean(value: Option<String>, what: &str) -> anyhow::Result<Option<String>> {
    let Some(value) = value else {
        return Ok(None);
    };
    let value = value.trim();
    if value.is_empty() || value.eq_ignore_ascii_case("null") {
        return Ok(None);
    }
    if value.chars().count() > MAX_TEXT_CHARS {
        return Err(anyhow!("{what} exceeds {MAX_TEXT_CHARS} characters"));
    }
    Ok(Some(value.to_string()))
}

fn check_points(points: Option<u32>, what: &str) -> anyhow::Result<Option<u32>> {
    match points {
        Some(points) if points > 100 => Err(anyhow!("{what} points must be 0..=100")),
        points => Ok(points),
    }
}

/// Parse and validate a refinement reply (or a hand-written JSON file). A saved output of
/// `item refine --json`, which wraps the refinement under `refinement`, is accepted as well.
/// A refinement that proposes nothing is an error, so that applying it cannot seem to succeed.
pub fn parse_refinement(text: &str) -> anyhow::Result<Refinement> {
    let json = extract_json(text).ok_or_else(|| anyhow!("reply did not contain a JSON object"))?;
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|error| anyhow!("invalid refinement JSON: {error}"))?;
    let proposal = match value.get("refinement") {
        Some(inner) if inner.is_object() => inner,
        Some(_) => return Err(anyhow!("refinement must be a JSON object")),
        None => &value,
    };
    let raw: Refinement = serde_json::from_value(proposal.clone())
        .map_err(|error| anyhow!("invalid refinement JSON: {error}"))?;
    if raw.split.len() > MAX_SPLIT {
        return Err(anyhow!(
            "a split may propose at most {MAX_SPLIT} items, got {}",
            raw.split.len()
        ));
    }
    let mut split = Vec::with_capacity(raw.split.len());
    for (index, child) in raw.split.into_iter().enumerate() {
        let what = format!("split item {}", index + 1);
        let title = child.title.trim().to_string();
        if title.is_empty() {
            return Err(anyhow!("{what} has an empty title"));
        }
        if let Some(kind) = child.kind.as_deref().filter(|kind| !kind.trim().is_empty()) {
            ItemKind::from_str(kind).map_err(|_| anyhow!("{what} has unknown kind `{kind}`"))?;
        }
        split.push(SplitItem {
            title,
            kind: child.kind,
            points: check_points(child.points, &what)?,
            difficulty: child.difficulty,
            acceptance: clean(child.acceptance, &format!("{what} acceptance"))?,
            description: clean(child.description, &format!("{what} description"))?,
        });
    }
    let refinement = Refinement {
        description: clean(raw.description, "description")?,
        acceptance: clean(raw.acceptance, "acceptance")?,
        points: check_points(raw.points, "item")?,
        difficulty: raw.difficulty,
        split,
        notes: clean(raw.notes, "notes")?,
    };
    if refinement.description.is_none()
        && refinement.acceptance.is_none()
        && refinement.points.is_none()
        && refinement.difficulty.is_none()
        && refinement.split.is_empty()
        && refinement.notes.is_none()
    {
        return Err(anyhow!("the refinement is empty: nothing to apply"));
    }
    Ok(refinement)
}

/// Ask the configured planner backend for a refinement.
pub fn request_refinement(
    planner: &SprintPlannerConfig,
    system: &str,
    cwd: &Path,
) -> anyhow::Result<Refinement> {
    let reply = run_turn(planner, &new_session_id(), system, cwd, REFINE_REQUEST)
        .map_err(|error: PlannerError| anyhow!("refine: {error}"))?;
    parse_refinement(&reply)
}

/// Write a confirmed refinement of `item`, which is as the planner has seen it: all of it, or
/// nothing. Acceptance, points and difficulty replace the item's, the description only fills a
/// missing one, and split items become backlog children of the refined item. What the refinement
/// does not mention stays as it is on the board by then.
///
/// It is refused if somebody else has changed in the meantime what it would replace.
/// `caller_pane` is as for [`Store::update_item`].
pub fn apply_refinement(
    store: &mut Store,
    item: &Item,
    refinement: &Refinement,
    caller_pane: Option<&str>,
) -> anyhow::Result<(Item, Vec<Item>)> {
    let edit = ItemEdit {
        points: refinement.points.map(Some),
        difficulty: refinement.difficulty.map(Some),
        description: refinement.description.clone().map(Some),
        acceptance: refinement.acceptance.clone().map(Some),
        ..ItemEdit::default()
    };
    let children: Vec<NewItem> = refinement
        .split
        .iter()
        .map(|child| new_child(item, child))
        .collect();
    store
        .refine_item(
            item,
            &edit,
            &children,
            refinement.notes.as_deref(),
            caller_pane,
        )
        .with_context(|| format!("{} was not refined, and nothing was written", item.key))
}

fn new_child(item: &Item, child: &SplitItem) -> NewItem {
    let kind = child
        .kind
        .as_deref()
        .and_then(|kind| ItemKind::from_str(kind).ok())
        .unwrap_or(ItemKind::Task);
    NewItem {
        kind,
        title: child.title.clone(),
        description: child.description.clone(),
        acceptance: child.acceptance.clone(),
        priority: item.priority,
        points: child.points,
        difficulty: child.difficulty,
        labels: item.labels.clone(),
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

/// One independent estimate.
#[derive(Debug, Clone, Serialize)]
pub struct Estimate {
    pub run: usize,
    pub points: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rationale: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawEstimate {
    points: Option<u32>,
    #[serde(default)]
    rationale: Option<String>,
}

pub fn parse_estimate(text: &str) -> anyhow::Result<(u32, Option<String>)> {
    let json = extract_json(text).ok_or_else(|| anyhow!("reply did not contain a JSON object"))?;
    let raw: RawEstimate =
        serde_json::from_str(json).map_err(|error| anyhow!("invalid estimate JSON: {error}"))?;
    let points = raw
        .points
        .ok_or_else(|| anyhow!("estimate has no points"))?;
    check_points(Some(points), "estimate")?;
    Ok((points, raw.rationale.filter(|text| !text.trim().is_empty())))
}

/// Run `runs` independent estimate sessions in parallel.
pub fn run_estimates(
    planner: &SprintPlannerConfig,
    system: &str,
    cwd: &Path,
    runs: usize,
) -> Vec<Estimate> {
    let handles: Vec<_> = (0..runs)
        .map(|run| {
            let planner = planner.clone();
            let system = system.to_string();
            let cwd = cwd.to_path_buf();
            std::thread::spawn(move || {
                let reply = run_turn(&planner, &new_session_id(), &system, &cwd, ESTIMATE_REQUEST)
                    .map_err(|error| anyhow!("{error}"))
                    .and_then(|reply| parse_estimate(&reply));
                match reply {
                    Ok((points, rationale)) => Estimate {
                        run: run + 1,
                        points: Some(points),
                        rationale,
                        error: None,
                    },
                    Err(error) => Estimate {
                        run: run + 1,
                        points: None,
                        rationale: None,
                        error: Some(format!("{error:#}")),
                    },
                }
            })
        })
        .collect();
    handles
        .into_iter()
        .enumerate()
        .map(|(run, handle)| {
            handle.join().unwrap_or(Estimate {
                run: run + 1,
                points: None,
                rationale: None,
                error: Some("estimator thread panicked".to_string()),
            })
        })
        .collect()
}

/// Spread of the successful estimates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct EstimateSpread {
    pub min: u32,
    pub max: u32,
    pub median: u32,
    /// True when estimates differ by more than one Fibonacci step, which is
    /// worth a conversation before a number is picked.
    pub diverges: bool,
}

const FIBONACCI: [u32; 9] = [0, 1, 2, 3, 5, 8, 13, 21, 34];

fn fibonacci_step(points: u32) -> usize {
    FIBONACCI
        .iter()
        .position(|step| *step >= points)
        .unwrap_or(FIBONACCI.len())
}

pub fn spread(estimates: &[Estimate]) -> Option<EstimateSpread> {
    let mut points: Vec<u32> = estimates
        .iter()
        .filter_map(|estimate| estimate.points)
        .collect();
    if points.is_empty() {
        return None;
    }
    points.sort_unstable();
    let min = points[0];
    let max = points[points.len() - 1];
    Some(EstimateSpread {
        min,
        max,
        median: points[points.len() / 2],
        diverges: fibonacci_step(max) > fibonacci_step(min) + 1,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::moves::tests::new_item;
    use crate::store::{ItemFilter, SprintFilter};

    #[test]
    fn parses_a_refinement_and_rejects_bad_splits() {
        let refinement = parse_refinement(
            "Here you go:\n{\"acceptance\":\"- works\",\"points\":5,\"description\":null,\
             \"split\":[{\"title\":\"Part A\",\"kind\":\"task\",\"points\":2}],\"notes\":\"\"}",
        )
        .expect("parse");
        assert_eq!(refinement.points, Some(5));
        assert_eq!(refinement.acceptance.as_deref(), Some("- works"));
        assert_eq!(refinement.description, None);
        assert_eq!(refinement.notes, None);
        assert_eq!(refinement.split[0].title, "Part A");

        assert!(parse_refinement(r#"{"split":[{"title":" "}]}"#).is_err());
        assert!(parse_refinement(r#"{"split":[{"title":"x","kind":"epic"}]}"#).is_err());
        assert!(parse_refinement(r#"{"points":500}"#).is_err());
        assert!(parse_refinement("no json").is_err());
    }

    #[test]
    fn a_saved_json_refinement_is_read_and_an_empty_one_is_refused() {
        let saved = r#"{"key":"S-1","applied":false,
                        "refinement":{"acceptance":"- works","points":5}}"#;
        let refinement = parse_refinement(saved).expect("parse saved output");
        assert_eq!(refinement.acceptance.as_deref(), Some("- works"));
        assert_eq!(refinement.points, Some(5));

        let applied = r#"{"key":"S-1","applied":true,"refinement":{"points":2},
                          "item":{},"children":[]}"#;
        assert_eq!(parse_refinement(applied).expect("parse").points, Some(2));

        for empty in [
            r#"{"key":"S-1","applied":false,"refinement":{}}"#,
            r#"{"key":"S-1","applied":false,"refinement":
                {"description":null,"acceptance":null,"points":null,"split":[]}}"#,
            "{}",
        ] {
            let error = parse_refinement(empty).expect_err(empty).to_string();
            assert!(error.contains("empty"), "{error}");
        }
        let error = parse_refinement(r#"{"key":"S-1","refinement":null}"#).expect_err("null");
        assert!(error.to_string().contains("JSON object"), "{error}");
    }

    #[test]
    fn a_refinement_says_how_hard_the_item_and_its_parts_are() {
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", None).unwrap();
        let mut new = NewItem {
            kind: ItemKind::Story,
            title: "sync".to_string(),
            description: None,
            acceptance: None,
            priority: 2,
            points: None,
            difficulty: Some(Difficulty::Easy),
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
        };
        let item = store.create_item(board.id, &new, None).unwrap();
        new.difficulty = None;
        let bare = store.create_item(board.id, &new, None).unwrap();

        let prompt = refine_system_prompt(&board, &item, &DorConfig::default(), None);
        assert!(prompt.contains("\nDifficulty: easy\n"), "{prompt}");
        assert!(prompt.contains(DIFFICULTY_RULES), "{prompt}");
        let prompt = refine_system_prompt(&board, &bare, &DorConfig::default(), None);
        assert!(prompt.contains("\nDifficulty: (none)\n"), "{prompt}");
        // The points are about something else.
        let prompt = estimate_system_prompt(&board, &item);
        assert!(!prompt.to_lowercase().contains("difficulty"), "{prompt}");

        let refinement = parse_refinement(
            r#"{"difficulty":"hard","split":[{"title":"a","difficulty":"easy"},{"title":"b"}]}"#,
        );
        let refinement = refinement.expect("parse");
        let (refined, parts) = apply_refinement(&mut store, &item, &refinement, None).unwrap();
        assert_eq!(refined.difficulty, Some(Difficulty::Hard));
        let parts: Vec<_> = parts.iter().map(|part| part.difficulty).collect();
        assert_eq!(parts, [Some(Difficulty::Easy), None]);

        // Without a word about it, the item keeps its own, and the JSON is as before.
        let silent = parse_refinement(r#"{"points":2,"split":[{"title":"c"}]}"#).expect("parse");
        assert!(
            !serde_json::to_string(&silent)
                .unwrap()
                .contains("difficulty")
        );
        let (kept, _) = apply_refinement(&mut store, &refined, &silent, None).unwrap();
        assert_eq!(kept.difficulty, Some(Difficulty::Hard));
        let error = parse_refinement(r#"{"difficulty":"tricky"}"#).expect_err("a name");
        let error = error.to_string();
        assert!(error.contains("`easy`, `medium`, `hard`"), "{error}");
    }

    fn everything(store: &Store, board: &Board) -> Vec<Item> {
        let filter = ItemFilter {
            status: None,
            sprint: SprintFilter::All,
            include_archived: true,
        };
        store.list_items(board.id, filter).expect("items")
    }

    #[test]
    fn a_refinement_only_writes_what_it_proposes() {
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", None).unwrap();
        let seen = store.create_item(board.id, &new_item("sync"), None);
        let seen = seen.unwrap();
        let change = ItemEdit {
            title: Some("sync all".to_string()),
            priority: Some(1),
            labels: Some(vec!["data".to_string()]),
            description: Some(Some("Written by hand.".to_string())),
            ..ItemEdit::default()
        };
        store.update_item(board.id, "S-1", &change, None).unwrap();

        let proposal = r#"{"points":5,"description":"Drafted.","split":[{"title":"a"}]}"#;
        let proposal = parse_refinement(proposal).expect("parse");
        let (item, children) = apply_refinement(&mut store, &seen, &proposal, None).unwrap();
        assert_eq!((item.title.as_str(), item.priority), ("sync all", 1));
        assert_eq!(item.points, Some(5));
        assert_eq!(item.description.as_deref(), Some("Written by hand."));
        assert_eq!(children[0].parent_id, Some(item.id));
        assert_eq!(children[0].priority, 1);
        assert_eq!(children[0].labels, ["data"]);
    }

    #[test]
    fn a_refinement_that_fails_halfway_leaves_nothing() {
        let root = tempfile::tempdir().expect("tempdir");
        let path = root.path().join("scrum.db");
        let mut store = Store::open(&path).expect("store");
        let board = store.get_or_create_board("demo", "Demo", None).unwrap();
        let item = store.create_item(board.id, &new_item("sync"), None);
        let item = item.unwrap();
        let state = |store: &Store| {
            let events = store.events_for_item(item.id).unwrap().len();
            (format!("{:?}", everything(store, &board)), events)
        };
        let before = state(&store);
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch(
            "CREATE TRIGGER refuse BEFORE INSERT ON item WHEN NEW.title = 'b'
             BEGIN SELECT RAISE(ABORT, 'not today'); END",
        )
        .unwrap();

        let proposal =
            r#"{"points":5,"acceptance":"- works","split":[{"title":"a"},{"title":"b"}]}"#;
        let proposal = parse_refinement(proposal).expect("parse");
        let error = apply_refinement(&mut store, &item, &proposal, None).unwrap_err();
        let error = format!("{error:#}");
        assert!(error.contains("S-1 was not refined"), "{error}");
        assert!(error.contains("not today"), "{error}");
        assert_eq!(state(&store), before);

        // So it can be written again, and nothing is there twice.
        db.execute_batch("DROP TRIGGER refuse").unwrap();
        let (item, _) = apply_refinement(&mut store, &item, &proposal, None).unwrap();
        assert_eq!(item.points, Some(5));
        let titles = everything(&store, &board)
            .into_iter()
            .map(|item| item.title);
        assert_eq!(titles.collect::<Vec<_>>(), ["sync", "a", "b"]);
    }

    #[test]
    fn estimates_report_divergence() {
        let estimate = |points| Estimate {
            run: 1,
            points: Some(points),
            rationale: None,
            error: None,
        };
        let close = spread(&[estimate(3), estimate(5), estimate(3)]).unwrap();
        assert_eq!((close.min, close.max, close.median), (3, 5, 3));
        assert!(!close.diverges);
        let far = spread(&[estimate(2), estimate(8)]).unwrap();
        assert!(far.diverges);
        assert!(spread(&[]).is_none());
        assert_eq!(
            parse_estimate(r#"{"points":8,"rationale":"big"}"#)
                .unwrap()
                .0,
            8
        );
        assert!(parse_estimate(r#"{"rationale":"?"}"#).is_err());
    }
}
