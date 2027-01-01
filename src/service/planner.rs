//! The headless planner that drafts sprints: what it is told, how it is run, and reading the sprint
//! plan and the requirements document in its answer.

use std::collections::BTreeMap;
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::str::FromStr;
use std::time::{Duration, SystemTime};

use jiff::civil::Date;

use crate::config::{PlannerKind, ResolvedPlanner, SprintPlannerConfig};
use crate::domain::{Board, Difficulty, Item, ItemKind, NewItem, Status, machine_name};
use crate::process::output_of_helper;
use crate::service::skills::SkillWorkflow;
use crate::store::{ReusedItem, Store, StoreError};

use super::whole_file::{
    ABANDONED_AFTER, is_partial_for, remove_abandoned_files, write_whole_file,
};

/// Sent as the final user message when the board asks for a structured plan.
pub const PLAN_REQUEST: &str =
    "Produce the final sprint plan JSON now, using everything above. Output only the JSON object.";

const MAX_ITEMS: usize = 100;
const MAX_TITLE_CHARS: usize = 200;
const MAX_TEXT_CHARS: usize = 8000;
const MAX_LABELS: usize = 20;
const MAX_LABEL_CHARS: usize = 40;
/// Requirements documents are prose, so they get a much larger budget than
/// item descriptions while still bounding what a runaway reply can write.
const MAX_DOC_CHARS: usize = 60_000;
const REQUIREMENTS_DIR: &str = "docs/requirements";

/// The directory where accepted requirements documents live.
pub fn requirements_dir(repo_root: &Path) -> PathBuf {
    repo_root.join(REQUIREMENTS_DIR)
}

/// One work item proposed by the planner, already validated and normalized.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SprintPlanItem {
    pub kind: ItemKind,
    pub title: String,
    pub description: Option<String>,
    pub acceptance: Option<String>,
    pub priority: u8,
    pub points: Option<u32>,
    /// As for a [`ReusedItem`]: `Some(None)` takes away what a reused item has.
    pub difficulty: Option<Option<Difficulty>>,
    pub labels: Vec<String>,
    /// Reuse this backlog item instead of creating a new one.
    pub existing_key: Option<String>,
    /// A short name that only this plan knows, for `depends_on` of other items.
    pub id: Option<String>,
    /// The ids in this plan and keys on the board that this item waits for.
    pub depends_on: Vec<String>,
    /// The item directly serves the Sprint Goal.
    pub goal_item: bool,
    /// The Machine to assign the item to.
    pub machine: Option<String>,
}

/// What a plan says instead of a difficulty to take it away from a reused item. Leaving it out,
/// or `null`, keeps the one that the item has.
const NO_DIFFICULTY: &str = "none";

/// How to judge the difficulty of an item, for every prompt that has an agent write items. The
/// Skill says the same.
pub(super) const DIFFICULTY_RULES: &str = "\
Give each item a `difficulty`. It says how hard the item is to get right, while the points say how
much work it is: a long but obvious change is easy, and a short one in concurrent code can be hard.
- easy: one look tells how to change it.
- medium: the way to do it is clear, and it takes code and tests.
- hard: it has to be designed first, spans several modules, or involves concurrency, migrations or
  protocols.
";

impl SprintPlanItem {
    /// What the plan says about the difficulty, in its own words.
    pub fn difficulty_label(&self) -> Option<&'static str> {
        let difficulty = self.difficulty?;
        Some(difficulty.map_or(NO_DIFFICULTY, Difficulty::as_str))
    }

    pub fn to_new_item(&self) -> NewItem {
        NewItem {
            kind: self.kind,
            title: self.title.clone(),
            description: self.description.clone(),
            acceptance: self.acceptance.clone(),
            priority: self.priority,
            points: self.points,
            difficulty: self.difficulty.flatten(),
            labels: self.labels.clone(),
            external_ref: None,
            workspace_id: None,
            pane_id: None,
            tab_id: None,
            agent_name: None,
            due_on: None,
            estimate_minutes: None,
            spent_minutes: None,
            goal_item: self.goal_item,
            machine: self.machine.clone(),
        }
    }
}

/// The points that the items of a plan will have once it is applied: a new item gets the points
/// the plan writes, and a reused item keeps the points it has on the board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanPoints {
    /// The points of each item, in the order of the plan.
    pub items: Vec<Option<u32>>,
    /// The points that the plan wrote for an item that keeps its points from the board and so
    /// do not take effect, in the order of the plan.
    pub ignored: Vec<Option<u32>>,
    /// The sum of the points in `items`.
    pub total: u32,
}

/// A validated sprint draft: a goal, a timebox and at least one work item.
#[derive(Debug, Clone)]
pub struct SprintPlan {
    pub goal: Option<String>,
    pub days: u32,
    pub items: Vec<SprintPlanItem>,
    /// A complete requirements/spec document produced under an adopted skill
    /// workflow. The app writes it to `docs/requirements/` when the plan is
    /// accepted.
    pub requirements: Option<String>,
    /// What applying the plan will give its items on the board, filled in by
    /// [`resolve_plan_points`]; while it is `None`, the points are those that the plan writes.
    pub resolved_points: Option<PlanPoints>,
}

impl SprintPlan {
    /// The items that have to be created.
    pub fn new_items(&self) -> Vec<NewItem> {
        let new = self.items.iter().filter(|item| item.existing_key.is_none());
        new.map(SprintPlanItem::to_new_item).collect()
    }

    /// Those that are on the board already.
    pub fn reused_items(&self) -> Vec<ReusedItem> {
        let reused = self.items.iter().filter_map(|item| {
            Some(ReusedItem {
                key: item.existing_key.clone()?,
                machine: item.machine.clone(),
                difficulty: item.difficulty,
            })
        });
        reused.collect()
    }

    /// The points that the item at `index` will have once the plan is applied. Before the plan
    /// is resolved against the board, these are the points that the plan writes.
    pub fn points_of(&self, index: usize) -> Option<u32> {
        match &self.resolved_points {
            Some(points) => points.items.get(index).copied().flatten(),
            None => self.items.get(index).and_then(|item| item.points),
        }
    }

    /// The points in the plan for the item at `index` that do not take effect, because the item
    /// keeps the points it has on the board.
    pub fn ignored_points(&self, index: usize) -> Option<u32> {
        self.resolved_points
            .as_ref()
            .and_then(|points| points.ignored.get(index).copied().flatten())
    }

    pub fn total_points(&self) -> u32 {
        match &self.resolved_points {
            Some(points) => points.total,
            None => self.items.iter().filter_map(|item| item.points).sum(),
        }
    }
}

/// [`system_prompt_with_context`] without the team's velocity.
#[cfg(test)]
pub fn system_prompt_with_skills(
    board: &Board,
    today: Date,
    workflow: Option<&SkillWorkflow>,
    backlog: &[Item],
    product_goal: Option<&str>,
) -> String {
    let none = BTreeMap::new();
    system_prompt_with_context(board, today, workflow, backlog, product_goal, None, &none)
}

/// The planner's instructions. The JSON contract must stay in sync with
/// [`parse_plan`] and the preview UI. When `workflow` is present, its skill
/// instructions are embedded and the contract asks for `requirements`. The
/// team's recent velocity, when known, is included to size the plan. Only a board that
/// knows `machines` hears of them, and how hard their items may be.
pub fn system_prompt_with_context(
    board: &Board,
    today: Date,
    workflow: Option<&SkillWorkflow>,
    backlog: &[Item],
    product_goal: Option<&str>,
    forecast: Option<&super::flow::VelocityForecast>,
    machines: &BTreeMap<String, Option<Difficulty>>,
) -> String {
    let repo = board.repo_root.as_deref().unwrap_or("(unknown)");
    let mut prompt = format!(
        r#"You are the sprint planner inside herdr-scrum, a personal Scrum board for coding-agent work.
Board: {board}
Repository: {repo}
Today: {today}

Talk with the user to turn rough requirements into exactly one sprint plan.
- Ask short, focused clarifying questions when scope, priorities or acceptance criteria are unclear.
- Prefer 3-10 deliverable work items; each item must be something a coding agent can finish.
- Use kind story/task/bug/infra/spike/improvement, priority 1 (highest) to 5 (lowest), and Fibonacci story points. A story is a new feature, a bug is a fix, and infra is a change to tools, CI, builds or deployment.
- Do not invent unrelated work, and do not write code.

## Difficulty
{difficulty}"#,
        board = board.name,
        repo = repo,
        today = today,
        difficulty = DIFFICULTY_RULES,
    );

    if let Some(goal) = product_goal {
        prompt.push_str(&format!(
            "\n## Product Goal\n{goal}\n\
             Propose a sprint goal and items that move the product toward this goal; \
             say so when the user's request does not serve it.\n"
        ));
    }

    if let Some(forecast) = forecast {
        prompt.push_str(&format!(
            "\n## Capacity\nRecent velocity: {} points per sprint on average over the last {} \
             closed sprint(s) (range {}–{}). Size the plan to about that many points and say so \
             when the user asks for more.\n",
            forecast.average_points, forecast.sprints, forecast.min_points, forecast.max_points
        ));
    }

    prompt.push_str("\n## Existing backlog\n");
    let plannable: Vec<&Item> = backlog
        .iter()
        .filter(|item| {
            item.archived_at.is_none() && !matches!(item.status, Status::Done | Status::Cancelled)
        })
        .collect();
    if plannable.is_empty() {
        prompt.push_str(
            "The product backlog is empty; every item will be new, and `existing_key` must\n\
             be `null`.\n",
        );
    } else {
        prompt.push_str(
            "Reuse an existing item by setting `existing_key` to its key instead of\n\
             creating a duplicate. It keeps its difficulty if you leave `difficulty` `null`; set\n\
             it if the item has none (`-`) or the user wants another one. Never invent a key;\n\
             only these keys are valid (key | kind | priority | points | difficulty | title):\n",
        );
        for item in plannable.iter().take(MAX_ITEMS).copied() {
            let points = item
                .points
                .map(|points| points.to_string())
                .unwrap_or_else(|| "-".to_string());
            prompt.push_str(&format!(
                "- {} | {} | P{} | {} | {} | {}\n",
                item.key,
                item.kind.as_str(),
                item.priority,
                points,
                item.difficulty.map_or("-", Difficulty::as_str),
                item.title
            ));
        }
    }

    let actions: Vec<&Item> = backlog
        .iter()
        .filter(|item| {
            item.kind == ItemKind::Improvement
                && !matches!(item.status, Status::Done | Status::Cancelled)
        })
        .collect();
    if !actions.is_empty() {
        prompt.push_str(
            "\n## Open retrospective action items\n\
             These improvements came out of earlier retrospectives and are still open.\n\
             Recommend pulling at least one into this sprint (via `existing_key`) so the\n\
             retrospective has an effect; mention which one you chose and why, and drop it\n\
             only if the user declines.\n",
        );
        for item in actions.iter().take(MAX_ITEMS) {
            prompt.push_str(&format!(
                "- {} | P{} | {}\n",
                item.key, item.priority, item.title
            ));
        }
    }

    let machine_field = if machines.is_empty() {
        ""
    } else {
        let names = machines.iter().map(|(name, limit)| match limit {
            Some(limit) => format!("{name} (up to {limit})"),
            None => name.clone(),
        });
        prompt.push_str(&format!(
            "\n## Machines\nAn item can be assigned to one of the user's machines: {}.\n\
             Set `machine` to its name if the user says where an item is to be worked on; \
             leave it `null` otherwise.\n",
            names.collect::<Vec<_>>().join(", ")
        ));
        if machines.values().any(Option::is_some) {
            prompt.push_str(
                "A machine that is \"up to\" a difficulty refuses harder items, and an item without \
                 a difficulty counts as medium. If the user wants such an item there, ask what \
                 is to be done about it.\n",
            );
        }
        ",\n      \"machine\": null"
    };

    let requirements_field = match workflow {
        Some(workflow) => {
            prompt.push_str(&format!(
                r#"
## Requirements workflow

The user has the {label} installed. Follow this workflow for the conversation.
These are the skill instructions; they take precedence over generic habits,
but the JSON contract at the end always wins.

{instructions}

Adaptation for this headless planner:
- You have no tools and cannot read or write files or dispatch sub-agents.
  Rely on the conversation and the board/repository metadata above.
- Do not tell the user you saved a file; the app saves `requirements` to
  `{REQUIREMENTS_DIR}/<sprint-name>.md` in the repository when they accept
  the plan.
- Keep the document self-contained and written for a coding agent that has not
  seen this conversation.
"#,
                label = workflow.set.label(),
                instructions = workflow.instructions,
            ));
            "\n  \"requirements\": \"# Title\\n\\nComplete Markdown requirements document.\","
        }
        None => "",
    };

    prompt.push_str(
        "\n## Dependencies\n\
         An item may wait for others. Give an item a short `id` (a name used only in this \
         plan) when another item refers to it, and list what an item waits for in \
         `depends_on`: the `id` of an item in this plan or the key of an item that is \
         already on the board, such as \"S-20\". An item that reuses a backlog item may \
         also be named by its key. Dependencies must not form a cycle and an item cannot \
         depend on itself. Leave `id` `null` and `depends_on` empty when an item has \
         neither.\n",
    );

    prompt.push_str(&format!(
        r#"
When the user asks for the final plan, reply with ONLY a JSON object. No markdown fences, no prose:
{{
  "goal": "one sentence sprint goal",
  "days": 14,{requirements_field}
  "items": [
    {{
      "title": "short imperative title",
      "kind": "story|task|bug|infra|spike|improvement",
      "priority": 1,
      "points": 3,
      "difficulty": "easy|medium|hard",
      "labels": ["area"],
      "description": "what to do",
      "acceptance": "- how to verify it\n- one list item per criterion",
      "existing_key": null,
      "id": null,
      "depends_on": [],
      "goal_item": true{machine_field}
    }}
  ]
}}

Write `acceptance` as a Markdown list with one `- ` item per criterion, even if there
is only one: a reviewer judges every list item on its own.
Set `goal_item` to true for items that directly deliver the sprint goal and
false for supporting or unrelated work, so goal progress can be tracked."#
    ));

    prompt
}

#[derive(Debug, serde::Deserialize)]
struct RawPlan {
    #[serde(default)]
    goal: Option<String>,
    #[serde(default)]
    days: Option<u32>,
    #[serde(default)]
    requirements: Option<String>,
    #[serde(default)]
    items: Vec<RawItem>,
}

#[derive(Debug, serde::Deserialize)]
struct RawItem {
    #[serde(default)]
    title: String,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    priority: Option<u8>,
    #[serde(default)]
    points: Option<u32>,
    #[serde(default)]
    difficulty: Option<String>,
    #[serde(default)]
    labels: Vec<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    acceptance: Option<String>,
    #[serde(default)]
    existing_key: Option<String>,
    #[serde(default, deserialize_with = "plan_id")]
    id: Option<String>,
    #[serde(default)]
    depends_on: Option<Vec<String>>,
    #[serde(default)]
    goal_item: bool,
    #[serde(default)]
    machine: Option<String>,
}

/// An item's `id` in a plan is a string. A number, as `export --format json` writes the
/// database id of an item, is not a plan id and is ignored, so that an export is still a plan.
fn plan_id<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = <Option<serde_json::Value> as serde::Deserialize>::deserialize(deserializer)?;
    Ok(value.and_then(|value| match value {
        serde_json::Value::String(id) => Some(id),
        _ => None,
    }))
}

/// Parse the planner's reply into a validated plan.
///
/// Models occasionally wrap JSON in a fence or add a sentence, so the first
/// `{` through the last `}` is extracted before parsing.
pub fn parse_plan(text: &str, default_days: u32) -> Result<SprintPlan, PlannerError> {
    let json = extract_json(text)
        .ok_or_else(|| PlannerError::Parse("reply did not contain a JSON object".to_string()))?;
    let raw: RawPlan = serde_json::from_str(json)
        .map_err(|error| PlannerError::Parse(format!("invalid JSON: {error}")))?;

    if raw.items.is_empty() {
        return Err(PlannerError::Parse("plan contains no items".to_string()));
    }
    if raw.items.len() > MAX_ITEMS {
        return Err(PlannerError::Parse(format!(
            "plan contains {} items; the limit is {MAX_ITEMS}",
            raw.items.len()
        )));
    }

    let days = raw.days.unwrap_or(default_days);
    if !crate::domain::is_valid_sprint_length(days) {
        return Err(PlannerError::Parse(format!(
            "sprint days must be 1..={}, got {days}",
            crate::domain::MAX_SPRINT_DAYS
        )));
    }
    let goal = clean_text(raw.goal.as_deref().unwrap_or(""), 500, "goal")?;

    let mut items = Vec::with_capacity(raw.items.len());
    for (index, item) in raw.items.into_iter().enumerate() {
        let number = index + 1;
        let title = item.title.trim();
        if title.is_empty() {
            return Err(PlannerError::Parse(format!(
                "item {number} has an empty title"
            )));
        }
        if title.chars().count() > MAX_TITLE_CHARS {
            return Err(PlannerError::Parse(format!(
                "item {number} title exceeds {MAX_TITLE_CHARS} characters"
            )));
        }

        let kind = match item
            .kind
            .as_deref()
            .map(str::trim)
            .filter(|kind| !kind.is_empty())
        {
            None => ItemKind::Task,
            Some(kind) => ItemKind::from_str(kind).map_err(|_| {
                PlannerError::Parse(format!("item {number} has unknown kind `{kind}`"))
            })?,
        };

        let priority = item.priority.unwrap_or(3);
        if !(1..=5).contains(&priority) {
            return Err(PlannerError::Parse(format!(
                "item {number} priority must be 1..=5, got {priority}"
            )));
        }
        if item.points.is_some_and(|points| points > 100) {
            return Err(PlannerError::Parse(format!(
                "item {number} points must be 0..=100"
            )));
        }

        let difficulty = match item.difficulty.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(name) if name.eq_ignore_ascii_case(NO_DIFFICULTY) => Some(None),
            Some(name) => Some(Some(name.parse().map_err(|_| {
                PlannerError::Parse(format!(
                    "item {number} has unknown difficulty `{name}`; use one of {}, or \
                     {NO_DIFFICULTY} to clear it",
                    Difficulty::names()
                ))
            })?)),
        };

        let mut labels = Vec::new();
        for label in item.labels {
            let label = label.trim();
            if label.is_empty() {
                continue;
            }
            if label.chars().count() > MAX_LABEL_CHARS {
                return Err(PlannerError::Parse(format!(
                    "item {number} label exceeds {MAX_LABEL_CHARS} characters"
                )));
            }
            if !labels.iter().any(|existing| existing == label) {
                labels.push(label.to_string());
            }
            if labels.len() > MAX_LABELS {
                return Err(PlannerError::Parse(format!(
                    "item {number} has more than {MAX_LABELS} labels"
                )));
            }
        }

        let description = clean_text(
            item.description.as_deref().unwrap_or(""),
            MAX_TEXT_CHARS,
            &format!("item {number} description"),
        )?;
        let acceptance = clean_text(
            item.acceptance.as_deref().unwrap_or(""),
            MAX_TEXT_CHARS,
            &format!("item {number} acceptance"),
        )?;

        let id = item
            .id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_string);
        let existing_key = item
            .existing_key
            .as_deref()
            .map(str::trim)
            .filter(|key| !key.is_empty())
            .map(|key| key.to_ascii_uppercase());
        if let Some(key) = &existing_key
            && items
                .iter()
                .any(|seen: &SprintPlanItem| seen.existing_key.as_deref() == Some(key.as_str()))
        {
            return Err(PlannerError::Parse(format!(
                "item {number} reuses {key} more than once"
            )));
        }
        if let Some(id) = &id {
            for (earlier, seen) in items.iter().enumerate() {
                if seen
                    .id
                    .as_deref()
                    .is_some_and(|seen| seen.eq_ignore_ascii_case(id))
                {
                    return Err(PlannerError::Parse(format!(
                        "item {number} has id `{id}`, which item {} already uses",
                        earlier + 1
                    )));
                }
                if seen
                    .existing_key
                    .as_deref()
                    .is_some_and(|key| key.eq_ignore_ascii_case(id))
                {
                    return Err(PlannerError::Parse(format!(
                        "item {number} has id `{id}`, which is the key of item {}",
                        earlier + 1
                    )));
                }
            }
            if existing_key
                .as_deref()
                .is_some_and(|key| key.eq_ignore_ascii_case(id))
            {
                return Err(PlannerError::Parse(format!(
                    "item {number} has id `{id}`, which is the key of an item in the plan"
                )));
            }
        }
        let label = plan_item_label(number, id.as_deref(), existing_key.as_deref());
        let mut depends_on: Vec<String> = Vec::new();
        for reference in item.depends_on.unwrap_or_default() {
            let reference = reference.trim();
            if reference.is_empty() {
                return Err(PlannerError::Parse(format!(
                    "{label} depends on an empty name"
                )));
            }
            let itself = id
                .as_deref()
                .is_some_and(|own| own.eq_ignore_ascii_case(reference))
                || existing_key
                    .as_deref()
                    .is_some_and(|key| key.eq_ignore_ascii_case(reference));
            if itself {
                return Err(PlannerError::Parse(format!(
                    "{label} cannot depend on itself"
                )));
            }
            if !depends_on
                .iter()
                .any(|seen: &String| seen.eq_ignore_ascii_case(reference))
            {
                depends_on.push(reference.to_string());
            }
        }

        let machine = item.machine.as_deref().map(str::trim);
        let machine = machine
            .filter(|name| !name.is_empty())
            .map(|name| {
                machine_name(name).map_err(|error| {
                    PlannerError::Parse(format!("item {number}: {error}, not `{name}`"))
                })
            })
            .transpose()?;

        items.push(SprintPlanItem {
            kind,
            title: title.to_string(),
            description,
            acceptance,
            priority,
            points: item.points,
            difficulty,
            labels,
            existing_key,
            id,
            depends_on,
            goal_item: item.goal_item,
            machine,
        });
    }

    let requirements = clean_document(raw.requirements.as_deref().unwrap_or(""))?;

    Ok(SprintPlan {
        goal,
        days,
        items,
        requirements,
        resolved_points: None,
    })
}

/// Check that every item a plan reuses is on the board and can still join a sprint.
///
/// Accepting a plan checks this as well, before it writes anything, but a preview or a dry
/// run has to say so before the human is asked.
pub fn check_plan_reuse(store: &Store, board: &Board, plan: &SprintPlan) -> anyhow::Result<()> {
    for (index, item) in plan.items.iter().enumerate() {
        let Some(key) = item.existing_key.as_deref() else {
            continue;
        };
        let label = plan_item_label(index + 1, item.id.as_deref(), Some(key));
        let Some(existing) = store.get_item(board.id, key)? else {
            return Err(PlannerError::Parse(format!(
                "{label} reuses `{key}`, which is not an item on the board"
            ))
            .into());
        };
        if matches!(existing.status, Status::Done | Status::Cancelled) {
            return Err(PlannerError::Parse(format!(
                "{label} reuses `{key}`, which is {} and cannot join a sprint",
                existing.status.label()
            ))
            .into());
        }
    }
    Ok(())
}

/// The points that the items of `plan` will have once it is applied: a new item gets the points
/// the plan writes, and a reused item keeps the points it has on the board. The points that the
/// plan writes for a reused item do not take effect when they differ from those on the board;
/// they are in [`PlanPoints::ignored`].
pub fn resolve_plan_points(
    store: &Store,
    board: &Board,
    plan: &SprintPlan,
) -> Result<PlanPoints, StoreError> {
    let mut items = Vec::with_capacity(plan.items.len());
    let mut ignored = Vec::with_capacity(plan.items.len());
    let mut total = 0;
    for item in &plan.items {
        let (points, plan_ignored) = match item.existing_key.as_deref() {
            Some(key) => {
                let existing = store
                    .get_item(board.id, key)?
                    .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
                let plan_ignored = item
                    .points
                    .filter(|&points| Some(points) != existing.points);
                (existing.points, plan_ignored)
            }
            None => (item.points, None),
        };
        total += points.unwrap_or(0);
        items.push(points);
        ignored.push(plan_ignored);
    }
    Ok(PlanPoints {
        items,
        ignored,
        total,
    })
}

/// How an error of a plan names one of its items.
pub(super) fn plan_item_label(
    number: usize,
    id: Option<&str>,
    existing_key: Option<&str>,
) -> String {
    let mut parts = Vec::new();
    if let Some(id) = id {
        parts.push(format!("id `{id}`"));
    }
    if let Some(key) = existing_key {
        parts.push(format!("key `{key}`"));
    }
    if parts.is_empty() {
        format!("item {number}")
    } else {
        format!("item {number} ({})", parts.join(", "))
    }
}

fn clean_document(value: &str) -> Result<Option<String>, PlannerError> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    if value.chars().count() > MAX_DOC_CHARS {
        return Err(PlannerError::Parse(format!(
            "requirements document exceeds {MAX_DOC_CHARS} characters"
        )));
    }
    Ok(Some(value.to_string()))
}

/// Validate a requirements document supplied by an agent.
pub fn validate_requirements_document(value: &str) -> Result<Option<String>, PlannerError> {
    clean_document(value)
}

/// The path a requirements document for `sprint_name` would use.
///
/// Mirrors [`save_requirements_doc`]'s suffix rule without writing anything,
/// so a dry run can show the exact target.
pub fn requirements_doc_path(repo_root: &Path, sprint_name: &str) -> PathBuf {
    let stem = sanitize_file_stem(sprint_name);
    let mut path = repo_root.join(REQUIREMENTS_DIR).join(format!("{stem}.md"));
    let mut suffix = 2;
    while path.exists() {
        path = repo_root
            .join(REQUIREMENTS_DIR)
            .join(format!("{stem}-{suffix}.md"));
        suffix += 1;
    }
    path
}

/// Write an accepted requirements document under `<repo>/docs/requirements/`.
///
/// The sprint name becomes the file stem. If a document with that name already
/// exists, a numeric suffix keeps earlier sprints intact. The document is there as
/// a whole or not at all, so that a failed write leaves no partial file and a retry
/// keeps the name that it would have had. Temporary files that killed saves of any
/// requirements document left in the directory are deleted first, once nobody has
/// written them for [`ABANDONED_AFTER`]. Returns the written path.
pub fn save_requirements_doc(
    repo_root: &Path,
    sprint_name: &str,
    document: &str,
) -> Result<std::path::PathBuf, PlannerError> {
    let dir = requirements_dir(repo_root);
    std::fs::create_dir_all(&dir).map_err(|source| PlannerError::SaveDoc {
        path: dir.display().to_string(),
        source,
    })?;
    remove_abandoned_files(
        &dir,
        |candidate| is_partial_for(candidate, is_requirements_doc),
        ABANDONED_AFTER,
    );

    let path = requirements_doc_path(repo_root, sprint_name);

    let mut contents = document.trim().to_string();
    contents.push('\n');
    write_whole_file(&path, &contents, None).map_err(|source| PlannerError::SaveDoc {
        path: path.display().to_string(),
        source,
    })?;
    Ok(path)
}

/// Whether `target` is a name that [`save_requirements_doc`] can give a document: a sprint name
/// as [`sanitize_file_stem`] makes it, with the `-2`, `-3`, ... of a document that is already
/// there when it applies, and `.md`.
fn is_requirements_doc(target: &str) -> bool {
    let Some(stem) = target.strip_suffix(".md") else {
        return false;
    };
    let allowed = |ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.');
    let edge = |ch: char| allowed(ch) && !matches!(ch, '-' | '.');
    match (stem.chars().next(), stem.chars().last()) {
        (Some(first), Some(last)) => edge(first) && edge(last) && stem.chars().all(allowed),
        _ => false,
    }
}

fn sanitize_file_stem(value: &str) -> String {
    let stem: String = value
        .trim()
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
                ch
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

/// The JSON object in a reply that may also hold a fence or some prose.
pub(super) fn extract_json(text: &str) -> Option<&str> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    (end > start).then(|| &text[start..=end])
}

fn clean_text(value: &str, limit: usize, what: &str) -> Result<Option<String>, PlannerError> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    if value.chars().count() > limit {
        return Err(PlannerError::Parse(format!(
            "{what} exceeds {limit} characters"
        )));
    }
    Ok(Some(value.to_string()))
}

/// Claude Code and Oh My Pi require a lowercase UUID as the session
/// identifier, so the planner's conversation id is a UUID v4.
pub fn new_session_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let mut bytes = [0u8; 16];
    let random = std::fs::File::open("/dev/urandom").and_then(|mut file| {
        use std::io::Read;
        file.read_exact(&mut bytes)
    });
    if random.is_err() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos() as u64)
            .unwrap_or(0);
        let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let mut state =
            nanos ^ ((std::process::id() as u64) << 32) ^ sequence ^ 0x9e37_79b9_7f4a_7c15;
        for chunk in bytes.chunks_mut(8) {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            chunk.copy_from_slice(&state.to_le_bytes()[..chunk.len()]);
        }
    }

    // RFC 4122 version 4 (random) and variant 10xx.
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15],
    )
}

/// Where the planner runs for a board: its repository, if there is one.
pub fn planner_cwd(board: &Board) -> PathBuf {
    board
        .repo_root
        .as_deref()
        .map(PathBuf::from)
        .filter(|path| path.is_dir())
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Run one planner turn and return the assistant's stdout.
///
/// The process is polled instead of blocking forever, so a hung agent cannot
/// leave the TUI stuck in "thinking". Backends whose session API is not a
/// single fixed argument list (`claude`, `codex`) keep small state files under
/// the plugin state directory.
pub fn run_turn(
    planner: &SprintPlannerConfig,
    session: &str,
    system: &str,
    cwd: &Path,
    message: &str,
) -> Result<String, PlannerError> {
    let planner = planner.resolve();
    match planner.kind {
        PlannerKind::Claude => run_claude(&planner, session, system, cwd, message),
        PlannerKind::Codex => run_codex(&planner, session, system, cwd, message),
        PlannerKind::Pi | PlannerKind::Omp | PlannerKind::Custom => {
            let args = planner.expand_args(session, system, cwd);
            run_process(
                &planner.program,
                &args,
                cwd,
                message,
                planner.timeout(),
                None,
            )
        }
    }
}

fn run_process(
    program: &str,
    args: &[String],
    cwd: &Path,
    message: &str,
    timeout: Duration,
    reply_file: Option<&Path>,
) -> Result<String, PlannerError> {
    let mut command = Command::new(program);
    command.args(args).arg(message).current_dir(cwd);
    let output = output_of_helper(&mut command, timeout)
        .map_err(|source| PlannerError::Spawn {
            command: program.to_string(),
            source,
        })?
        .ok_or(PlannerError::Timeout(timeout.as_secs()))?;

    if !output.status.success() {
        return Err(PlannerError::Command {
            status: output.status.to_string(),
            message: truncate(&String::from_utf8_lossy(&output.stderr), 800),
        });
    }

    // Codex writes the final assistant message to `-o <file>`; some versions
    // also echo it on stdout. Prefer the file when it has content.
    let file_reply = reply_file
        .and_then(|path| std::fs::read_to_string(path).ok())
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty());
    if let Some(text) = file_reply {
        return Ok(text);
    }

    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if text.is_empty() {
        return Err(PlannerError::Empty);
    }
    Ok(text)
}

fn run_claude(
    planner: &ResolvedPlanner,
    session: &str,
    system: &str,
    cwd: &Path,
    message: &str,
) -> Result<String, PlannerError> {
    let marker = session_state_file(session, "claude")?;
    let base = planner.expand_args(session, system, cwd);
    let resumed = marker.exists();

    match run_claude_turn(planner, &base, session, cwd, message, resumed) {
        Ok(reply) => {
            write_marker(&marker);
            Ok(reply)
        }
        Err(PlannerError::Command {
            message: ref stderr,
            ..
        }) if !resumed && claude_session_exists(stderr) => {
            // An earlier attempt created the session but did not record it
            // (for example, the turn timed out after the agent replied).
            let reply = run_claude_turn(planner, &base, session, cwd, message, true)?;
            write_marker(&marker);
            Ok(reply)
        }
        Err(PlannerError::Command {
            message: ref stderr,
            ..
        }) if resumed && claude_session_missing(stderr) => {
            // The session was deleted; recreate it.
            let reply = run_claude_turn(planner, &base, session, cwd, message, false)?;
            write_marker(&marker);
            Ok(reply)
        }
        Err(error) => Err(error),
    }
}

fn run_claude_turn(
    planner: &ResolvedPlanner,
    base: &[String],
    session: &str,
    cwd: &Path,
    message: &str,
    resume: bool,
) -> Result<String, PlannerError> {
    let args = claude_turn_args(base, session, resume);
    run_process(
        &planner.program,
        &args,
        cwd,
        message,
        planner.timeout(),
        None,
    )
}

fn claude_turn_args(base: &[String], session: &str, resume: bool) -> Vec<String> {
    let mut args = base.to_vec();
    args.push(if resume { "--resume" } else { "--session-id" }.to_string());
    args.push(session.to_string());
    args
}

fn claude_session_exists(stderr: &str) -> bool {
    stderr.contains("already in use") || stderr.contains("already exists")
}

fn claude_session_missing(stderr: &str) -> bool {
    stderr.contains("No conversation found")
}

fn run_codex(
    planner: &ResolvedPlanner,
    session: &str,
    system: &str,
    cwd: &Path,
    message: &str,
) -> Result<String, PlannerError> {
    let id_file = session_state_file(session, "codex-id")?;
    let out_file = session_state_file(session, "codex-out")?;
    let _ = std::fs::remove_file(&out_file);
    let base = planner.expand_args(session, system, cwd);

    if let Some(id) = read_trimmed(&id_file) {
        let args = codex_resume_args(&base, &id, &out_file);
        match run_process(
            &planner.program,
            &args,
            cwd,
            message,
            planner.timeout(),
            Some(&out_file),
        ) {
            Ok(reply) => return Ok(reply),
            Err(PlannerError::Command {
                message: ref stderr,
                ..
            }) if stderr.contains("no rollout found") => {
                // Stale session id; fall through and start a new session.
            }
            Err(error) => return Err(error),
        }
    }

    let started = SystemTime::now();
    let args = codex_exec_args(&base, &out_file);
    let reply = run_process(
        &planner.program,
        &args,
        cwd,
        message,
        planner.timeout(),
        Some(&out_file),
    );
    // Remember the thread also when this turn failed, so that the next one can go on with the
    // conversation instead of starting a new one.
    match (find_codex_session_id(cwd, started), reply.is_ok()) {
        (Some(id), _) => {
            let _ = std::fs::write(&id_file, id);
        }
        (None, true) => {
            let _ = std::fs::write(&id_file, "last");
        }
        (None, false) => {}
    }
    reply
}

fn codex_exec_args(base: &[String], out: &Path) -> Vec<String> {
    let mut args = base.to_vec();
    args.push("-o".to_string());
    args.push(out.display().to_string());
    args
}

/// Turn the first-turn `exec` arguments into `exec resume` arguments.
///
/// `codex exec resume` does not expose `--sandbox`, so it stays on `exec`
/// (which accepts it before the subcommand) and is not repeated after
/// `resume`.
fn codex_resume_args(base: &[String], id: &str, out: &Path) -> Vec<String> {
    let mut args = vec![
        "exec".to_string(),
        "--sandbox".to_string(),
        "read-only".to_string(),
        "resume".to_string(),
    ];
    let mut index = 1;
    while index < base.len() {
        match base[index].as_str() {
            "--skip-git-repo-check" => {
                args.push(base[index].clone());
                index += 1;
            }
            "-c" | "--config" if index + 1 < base.len() => {
                args.push(base[index].clone());
                args.push(base[index + 1].clone());
                index += 2;
            }
            _ => index += 1,
        }
    }
    args.push("-o".to_string());
    args.push(out.display().to_string());
    if id == "last" {
        args.push("--last".to_string());
    } else {
        args.push(id.to_string());
    }
    args
}

fn find_codex_session_id(cwd: &Path, since: SystemTime) -> Option<String> {
    let root = crate::config::codex_home().join("sessions");
    find_codex_session_id_in(&root, cwd, since)
}

fn find_codex_session_id_in(root: &Path, cwd: &Path, since: SystemTime) -> Option<String> {
    let mut newest: Option<(SystemTime, String)> = None;
    visit_rollouts(root, 0, since, cwd, &mut newest);
    newest.map(|(_, id)| id)
}

fn visit_rollouts(
    dir: &Path,
    depth: usize,
    since: SystemTime,
    cwd: &Path,
    newest: &mut Option<(SystemTime, String)>,
) {
    if depth > 5 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            visit_rollouts(&path, depth + 1, since, cwd, newest);
            continue;
        }
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if !name.starts_with("rollout-") || !name.ends_with(".jsonl") {
            continue;
        }
        let Ok(modified) = entry.metadata().and_then(|meta| meta.modified()) else {
            continue;
        };
        if modified + Duration::from_secs(5) < since {
            continue;
        }
        let Some(id) = codex_rollout_id(&path, cwd) else {
            continue;
        };
        if newest
            .as_ref()
            .is_none_or(|(best_modified, _)| modified > *best_modified)
        {
            *newest = Some((modified, id));
        }
    }
}

fn codex_rollout_id(path: &Path, cwd: &Path) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let mut line = String::new();
    std::io::BufReader::new(file).read_line(&mut line).ok()?;
    let value: serde_json::Value = serde_json::from_str(&line).ok()?;
    let payload = value.get("payload")?;
    let id = payload.get("id")?.as_str()?.to_string();
    let session_cwd = payload.get("cwd")?.as_str()?;
    same_path(session_cwd, cwd).then_some(id)
}

fn same_path(candidate: &str, cwd: &Path) -> bool {
    let candidate = Path::new(candidate);
    if candidate == cwd {
        return true;
    }
    match (candidate.canonicalize(), cwd.canonicalize()) {
        (Ok(candidate), Ok(cwd)) => candidate == cwd,
        _ => false,
    }
}

fn session_state_file(session: &str, suffix: &str) -> Result<PathBuf, PlannerError> {
    let dir = crate::config::planner_state_dir();
    std::fs::create_dir_all(&dir).map_err(|source| PlannerError::State {
        path: dir.display().to_string(),
        source,
    })?;
    let safe: String = session
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    Ok(dir.join(format!("{safe}.{suffix}")))
}

fn read_trimmed(path: &Path) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

fn write_marker(path: &Path) {
    let _ = std::fs::write(path, b"1");
}

fn truncate(text: &str, limit: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= limit {
        return text.to_string();
    }
    format!("{}…", text.chars().take(limit).collect::<String>())
}

#[derive(Debug, thiserror::Error)]
pub enum PlannerError {
    #[error("failed to run {command}: {source}")]
    Spawn {
        command: String,
        #[source]
        source: std::io::Error,
    },

    #[error("planner timed out after {0}s")]
    Timeout(u64),

    #[error("planner exited with {status}: {message}")]
    Command { status: String, message: String },

    #[error("planner returned no output")]
    Empty,

    #[error("failed to prepare planner state in {path}: {source}")]
    State {
        path: String,
        #[source]
        source: std::io::Error,
    },

    #[error("invalid sprint plan: {0}")]
    Parse(String),

    #[error("failed to save the requirements document to {path}: {source}")]
    SaveDoc {
        path: String,
        #[source]
        source: std::io::Error,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::PlannerBackend;
    use crate::domain::ItemKind;
    use crate::store::{ItemFilter, SprintFilter, Store};
    use crate::test_script::for_at_most;

    use super::super::whole_file::ABANDONED_AFTER;

    fn item(title: &str) -> RawItem {
        RawItem {
            difficulty: None,
            title: title.to_string(),
            kind: None,
            priority: None,
            points: None,
            labels: Vec::new(),
            description: None,
            acceptance: None,
            existing_key: None,
            id: None,
            depends_on: None,
            goal_item: false,
            machine: None,
        }
    }

    fn raw_plan(items: Vec<RawItem>) -> RawPlan {
        RawPlan {
            goal: Some("ship it".to_string()),
            days: Some(7),
            requirements: None,
            items,
        }
    }

    #[test]
    fn a_plan_says_how_hard_its_items_are() {
        let plan = |difficulty: &str| {
            let item = format!(r#"{{"title":"work","difficulty":{difficulty}}}"#);
            parse_plan(&format!(r#"{{"items":[{item}]}}"#), 7)
        };
        for (given, expected, label) in [
            (r#""easy""#, Some(Some(Difficulty::Easy)), Some("easy")),
            (r#"" Hard ""#, Some(Some(Difficulty::Hard)), Some("hard")),
            (r#""none""#, Some(None), Some("none")),
            ("\"\"", None, None),
            ("null", None, None),
        ] {
            let plan = plan(given).expect(given);
            assert_eq!(plan.items[0].difficulty, expected, "{given}");
            assert_eq!(plan.items[0].difficulty_label(), label, "{given}");
            let new = &plan.new_items()[0];
            assert_eq!(new.difficulty, expected.flatten(), "{given}");
        }
        let error = plan(r#""tricky""#).expect_err("a name").to_string();
        assert!(
            error.contains(
                "item 1 has unknown difficulty `tricky`; use one of easy, medium, hard, or none \
                 to clear it"
            ),
            "{error}"
        );
    }

    /// The board plans with this prompt, and an agent that splits requirements goes by the Skill.
    #[test]
    fn the_planner_and_the_skill_judge_the_difficulty_alike() {
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", None).unwrap();
        let today = jiff::civil::date(2026, 12, 29);
        let prompt = system_prompt_with_skills(&board, today, None, &[], None);
        let skill = include_str!("../../skills/herdr-scrum/SKILL.md");
        let one_line = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
        let (prompt, skill) = (one_line(&prompt), one_line(skill));
        for rule in [
            "one look tells how to change it",
            "the way to do it is clear, and it takes code and tests",
            "it has to be designed first, spans several modules, or involves concurrency, \
             migrations or protocols",
        ] {
            assert!(prompt.contains(rule), "{rule} is not in the prompt");
            assert!(skill.contains(rule), "{rule} is not in the skill");
        }
        for text in [&prompt, &skill] {
            assert!(
                text.contains("\"difficulty\": \""),
                "no example of the plan has it"
            );
        }
    }

    #[test]
    fn parses_json_inside_a_markdown_fence() {
        let reply = r#"Here is the plan:
```json
{"goal":"ship it","days":7,"items":[{"title":"Do the thing","kind":"bug","priority":1,"points":3,"labels":["ui"],"description":"fix it","acceptance":"it works"}]}
```"#;

        let plan = parse_plan(reply, 14).expect("plan");
        assert_eq!(plan.goal.as_deref(), Some("ship it"));
        assert_eq!(plan.days, 7);
        assert_eq!(plan.items.len(), 1);
        let item = &plan.items[0];
        assert_eq!(item.kind, ItemKind::Bug);
        assert_eq!(item.priority, 1);
        assert_eq!(item.points, Some(3));
        assert_eq!(item.labels, vec!["ui"]);
        assert_eq!(item.description.as_deref(), Some("fix it"));
        assert_eq!(item.acceptance.as_deref(), Some("it works"));
    }

    #[test]
    fn fills_defaults_for_optional_fields() {
        let plan = parse_plan(r#"{"items":[{"title":"Only a title"}]}"#, 14).expect("plan");
        assert_eq!(plan.days, 14);
        assert_eq!(plan.goal, None);
        let item = &plan.items[0];
        assert_eq!(item.kind, ItemKind::Task);
        assert_eq!(item.priority, 3);
        assert_eq!(item.points, None);
        assert!(item.labels.is_empty());
    }

    #[test]
    fn a_plan_can_call_a_kind_as_the_board_does() {
        for (text, kind) in [
            ("infra", ItemKind::Infra),
            ("feature", ItemKind::Story),
            ("Fix", ItemKind::Bug),
        ] {
            let plan = format!(r#"{{"items":[{{"title":"t","kind":"{text}"}}]}}"#);
            assert_eq!(parse_plan(&plan, 14).expect("plan").items[0].kind, kind);
        }
    }

    #[test]
    fn parses_existing_keys_for_reuse() {
        let plan = parse_plan(
            r#"{"items":[{"title":"Reuse","existing_key":" s-3 "}]}"#,
            14,
        )
        .expect("plan");
        assert_eq!(plan.items[0].existing_key.as_deref(), Some("S-3"));

        let plan = parse_plan(r#"{"items":[{"title":"New"}]}"#, 14).expect("plan");
        assert_eq!(plan.items[0].existing_key, None);
    }

    #[test]
    fn parses_ids_and_what_items_wait_for() {
        let plan = parse_plan(
            r#"{"items":[
                {"title":"csv","id":" csv ","depends_on":[]},
                {"title":"button","id":"button","depends_on":["CSV","S-20","s-20"]},
                {"title":"mail","depends_on":null}
            ]}"#,
            14,
        )
        .expect("plan");
        assert_eq!(plan.items[0].id.as_deref(), Some("csv"));
        assert!(plan.items[0].depends_on.is_empty());
        assert_eq!(plan.items[1].id.as_deref(), Some("button"));
        assert_eq!(plan.items[1].depends_on, vec!["CSV", "S-20"]);
        assert_eq!(plan.items[2].id, None);
        assert!(plan.items[2].depends_on.is_empty());

        let plan = parse_plan(r#"{"items":[{"title":"exported","id":1}]}"#, 14).expect("plan");
        assert_eq!(
            plan.items[0].id, None,
            "a database id from an export is not a plan id"
        );
    }

    #[test]
    fn rejects_a_repeated_id() {
        let error = parse_plan(
            r#"{"items":[{"title":"a","id":"csv"},{"title":"b","id":" CSV "}]}"#,
            14,
        )
        .expect_err("duplicate id");
        assert!(
            matches!(error, PlannerError::Parse(ref message)
                if message.contains("item 2") && message.contains("already uses")),
            "{error}"
        );

        let error = parse_plan(
            r#"{"items":[{"title":"a","existing_key":"S-3","id":"S-3"}]}"#,
            14,
        )
        .expect_err("id is a key");
        assert!(
            matches!(error, PlannerError::Parse(ref message)
                if message.contains("item 1") && message.contains("key of an item")),
            "{error}"
        );
    }

    #[test]
    fn rejects_an_item_that_waits_for_itself() {
        let error = parse_plan(
            r#"{"items":[{"title":"a","id":"csv","depends_on":["CSV"]}]}"#,
            14,
        )
        .expect_err("self");
        assert!(
            matches!(error, PlannerError::Parse(ref message)
                if message.contains("item 1") && message.contains("itself")),
            "{error}"
        );

        let error = parse_plan(
            r#"{"items":[{"title":"a","existing_key":"S-3","depends_on":["s-3"]}]}"#,
            14,
        )
        .expect_err("self by key");
        assert!(
            matches!(error, PlannerError::Parse(ref message)
                if message.contains("item 1") && message.contains("itself")),
            "{error}"
        );
    }

    #[test]
    fn the_planner_hears_of_ids_and_dependencies() {
        let board = Board {
            id: 1,
            slug: "demo".to_string(),
            name: "Demo".to_string(),
            repo_root: Some("/tmp/demo".to_string()),
            workspace_id: None,
            created_at: "2026-12-10T00:00:00Z".to_string(),
            archived_at: None,
        };
        let prompt =
            system_prompt_with_skills(&board, jiff::civil::date(2026, 12, 10), None, &[], None);
        assert!(prompt.contains("\"id\": null,"), "{prompt}");
        assert!(prompt.contains("\"depends_on\": [],"), "{prompt}");
        assert!(prompt.contains("`depends_on`"), "{prompt}");
        assert!(prompt.contains("`id`"), "{prompt}");
        assert!(prompt.contains("cycle"), "{prompt}");
    }

    #[test]
    fn a_plan_can_name_the_machine_of_an_item() {
        let plan = |machine: &str| {
            let text =
                format!(r#"{{"items":[{{"title":"a"}},{{"title":"b","machine":{machine}}}]}}"#);
            parse_plan(&text, 14)
        };
        for (machine, expected) in [
            (r#"" mini ""#, Some("mini")),
            ("\"\"", None),
            ("null", None),
        ] {
            let plan = plan(machine).expect("plan");
            let new = plan.new_items();
            assert_eq!(new[0].machine, None);
            assert_eq!(new[1].machine.as_deref(), expected);
        }
        let error = plan(r#""Mac mini""#).expect_err("not a name");
        assert_eq!(
            error.to_string(),
            "invalid sprint plan: item 2: the name of a machine must be 1 to 32 lowercase \
             letters, digits or hyphens, not `Mac mini`"
        );
    }

    #[test]
    fn the_planner_hears_of_the_machines_that_a_board_knows() {
        let mut store = Store::open_in_memory().expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", None)
            .expect("board");
        let today = jiff::civil::date(2026, 12, 28);
        let prompt = |machines: &[(&str, Option<Difficulty>)]| {
            let machines = machines
                .iter()
                .map(|(name, limit)| (name.to_string(), *limit));
            let machines = machines.collect();
            system_prompt_with_context(&board, today, None, &[], None, None, &machines)
        };
        assert!(!prompt(&[]).contains("machine"));
        let limited = prompt(&[("air", None), ("mini", Some(Difficulty::Easy))]);
        assert!(
            limited.contains("the user's machines: air, mini (up to easy).\n"),
            "{limited}"
        );
        assert!(limited.contains("\nA machine that is \"up to\" a difficulty refuses harder"));
        let prompt = prompt(&[("air", None), ("mini", None)]);
        assert!(!prompt.contains("\"up to\""), "{prompt}");
        assert!(
            prompt.contains("the user's machines: air, mini.\n"),
            "{prompt}"
        );
        assert!(prompt.contains("      \"goal_item\": true,\n      \"machine\": null\n    }"));
    }

    #[test]
    fn rejects_duplicate_existing_keys() {
        let error = parse_plan(
            r#"{"items":[{"title":"a","existing_key":"S-1"},{"title":"b","existing_key":"s-1"}]}"#,
            14,
        )
        .unwrap_err();
        assert!(
            matches!(error, PlannerError::Parse(message) if message.contains("more than once"))
        );
    }

    #[test]
    fn system_prompt_lists_the_backlog_and_reuse_contract() {
        let mut store = Store::open_in_memory().expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", Some(std::path::Path::new("/tmp/demo")))
            .expect("board");
        store
            .create_item(
                board.id,
                &NewItem {
                    kind: ItemKind::Task,
                    title: "Old backlog item".to_string(),
                    description: None,
                    acceptance: None,
                    priority: 2,
                    points: Some(3),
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
                },
                None,
            )
            .expect("item");
        let backlog = store
            .list_items(
                board.id,
                ItemFilter {
                    status: None,
                    sprint: SprintFilter::Backlog,
                    include_archived: false,
                },
            )
            .expect("backlog");

        let prompt = system_prompt_with_skills(
            &board,
            jiff::civil::date(2026, 12, 10),
            None,
            &backlog,
            Some("Be the fastest notes app"),
        );
        assert!(prompt.contains("Existing backlog"));
        assert!(prompt.contains("## Product Goal\nBe the fastest notes app"));
        assert!(prompt.contains("S-1 | task | P2 | 3 | - | Old backlog item"));
        assert_eq!(
            prompt.matches("Reuse an existing item").count(),
            1,
            "{prompt}"
        );
        assert_eq!(prompt.matches("`existing_key`").count(), 1, "{prompt}");
        assert_eq!(prompt.matches("Never invent a key").count(), 1, "{prompt}");
        assert!(!prompt.contains("To pull an existing backlog item"));
        let mut hard = backlog[0].clone();
        hard.difficulty = Some(Difficulty::Hard);
        let today = jiff::civil::date(2026, 12, 10);
        let prompt = system_prompt_with_skills(&board, today, None, &[hard], None);
        assert!(prompt.contains("S-1 | task | P2 | 3 | hard | Old backlog item"));
        assert!(prompt.contains("existing_key"));
    }

    #[test]
    fn system_prompt_leaves_existing_key_null_when_the_backlog_is_empty() {
        let board = Board {
            id: 1,
            slug: "demo".to_string(),
            name: "Demo".to_string(),
            repo_root: Some("/tmp/demo".to_string()),
            workspace_id: None,
            created_at: "2026-12-10T00:00:00Z".to_string(),
            archived_at: None,
        };
        let prompt =
            system_prompt_with_skills(&board, jiff::civil::date(2026, 12, 10), None, &[], None);
        assert!(
            prompt.contains("`existing_key` must\nbe `null`"),
            "{prompt}"
        );
        assert_eq!(prompt.matches("`existing_key`").count(), 1, "{prompt}");
        assert!(!prompt.contains("Never invent a key"), "{prompt}");
        assert!(!prompt.contains("Reuse an existing item"), "{prompt}");
        assert!(
            !prompt.contains("To pull an existing backlog item"),
            "{prompt}"
        );
    }

    #[test]
    fn the_planner_is_not_offered_finished_items_to_reuse() {
        let mut store = Store::open_in_memory().expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", None)
            .expect("board");
        let open = store
            .create_item(board.id, &fn_item("open"), None)
            .expect("open");
        let done = store
            .create_item(board.id, &fn_item("finished"), None)
            .expect("done");
        for status in [
            Status::Ready,
            Status::InProgress,
            Status::Review,
            Status::Done,
        ] {
            store.move_item(board.id, &done.key, status).expect("move");
        }
        let backlog = store
            .list_items(
                board.id,
                ItemFilter {
                    status: None,
                    sprint: SprintFilter::Backlog,
                    include_archived: false,
                },
            )
            .expect("backlog");
        let today = jiff::civil::date(2026, 12, 10);
        let prompt = system_prompt_with_skills(&board, today, None, &backlog, None);
        assert!(prompt.contains(&format!("- {} |", open.key)), "{prompt}");
        let listed = |key: &str| {
            prompt
                .lines()
                .any(|line| line.starts_with(&format!("- {key} |")))
        };
        assert!(
            !listed(&done.key),
            "a finished item cannot be reused: {prompt}"
        );
        let only_done: Vec<Item> = backlog
            .into_iter()
            .filter(|item| item.id == done.id)
            .collect();
        let prompt = system_prompt_with_skills(&board, today, None, &only_done, None);
        assert!(prompt.contains("The product backlog is empty"), "{prompt}");
    }

    #[test]
    fn a_plan_cannot_reuse_a_missing_or_finished_item() {
        let mut store = Store::open_in_memory().expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", None)
            .expect("board");
        let new = fn_item("work");
        let done = store.create_item(board.id, &new, None).expect("done");
        let open = store.create_item(board.id, &new, None).expect("open");
        for status in [
            Status::Ready,
            Status::InProgress,
            Status::Review,
            Status::Done,
        ] {
            store.move_item(board.id, &done.key, status).expect("move");
        }
        let plan = |key: &str| {
            parse_plan(
                &format!(r#"{{"items":[{{"title":"again","existing_key":"{key}"}}]}}"#),
                14,
            )
            .expect("plan")
        };
        check_plan_reuse(&store, &board, &plan(&open.key)).expect("open item can be reused");
        let error = check_plan_reuse(&store, &board, &plan("S-99"))
            .expect_err("missing item")
            .to_string();
        assert!(
            error.contains("item 1") && error.contains("S-99") && error.contains("not an item"),
            "{error}"
        );
        let error = check_plan_reuse(&store, &board, &plan(&done.key))
            .expect_err("finished item")
            .to_string();
        assert!(
            error.contains("item 1") && error.contains(&done.key) && error.contains("Done"),
            "{error}"
        );
    }

    #[test]
    fn a_plan_preview_keeps_the_points_of_reused_items() {
        let mut store = Store::open_in_memory().expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", None)
            .expect("board");
        let mut reused = fn_item("reused");
        reused.points = Some(5);
        let reused = store.create_item(board.id, &reused, None).expect("reused");
        let no_points = store
            .create_item(board.id, &fn_item("no points"), None)
            .expect("no points");

        let plan = |key: &str, planned: Option<u32>| {
            let points = planned
                .map(|points| format!(r#","points":{points}"#))
                .unwrap_or_default();
            let text = format!(
                r#"{{"items":[{{"title":"fresh","points":2}},{{"title":"reuse","existing_key":"{key}"{points}}}]}}"#
            );
            let mut plan = parse_plan(&text, 14).expect("plan");
            let points = resolve_plan_points(&store, &board, &plan).expect("points");
            plan.resolved_points = Some(points);
            plan
        };

        let without_points = plan(&reused.key, None);
        assert_eq!(without_points.points_of(0), Some(2));
        assert_eq!(without_points.points_of(1), Some(5));
        assert_eq!(without_points.ignored_points(1), None);
        assert_eq!(without_points.total_points(), 7);

        let different = plan(&reused.key, Some(3));
        assert_eq!(different.points_of(1), Some(5));
        assert_eq!(different.ignored_points(1), Some(3));
        assert_eq!(different.total_points(), 7);

        let board_has_none = plan(&no_points.key, Some(3));
        assert_eq!(board_has_none.points_of(1), None);
        assert_eq!(board_has_none.ignored_points(1), Some(3));
        assert_eq!(board_has_none.total_points(), 2);
    }

    fn fn_item(title: &str) -> NewItem {
        NewItem {
            kind: ItemKind::Task,
            title: title.to_string(),
            description: None,
            acceptance: None,
            priority: 2,
            points: None,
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
    fn rejects_a_plan_without_items() {
        let error = parse_plan(r#"{"goal":"nothing to do"}"#, 14).unwrap_err();
        assert!(matches!(error, PlannerError::Parse(message) if message.contains("no items")));
    }

    #[test]
    fn rejects_unknown_kinds_and_bad_priorities() {
        let error = parse_plan(r#"{"items":[{"title":"x","kind":"chore"}]}"#, 14).unwrap_err();
        assert!(matches!(error, PlannerError::Parse(message) if message.contains("unknown kind")));

        let error = parse_plan(r#"{"items":[{"title":"x","priority":9}]}"#, 14).unwrap_err();
        assert!(matches!(error, PlannerError::Parse(message) if message.contains("priority")));
    }

    #[test]
    fn rejects_missing_json() {
        let error = parse_plan("I need more details first.", 14).unwrap_err();
        assert!(matches!(error, PlannerError::Parse(message) if message.contains("JSON")));
    }

    #[test]
    fn system_prompt_mentions_the_board_and_contract() {
        let board = Board {
            id: 1,
            slug: "demo".to_string(),
            name: "Demo".to_string(),
            repo_root: Some("/tmp/demo".to_string()),
            workspace_id: None,
            created_at: "2026-12-10T00:00:00Z".to_string(),
            archived_at: None,
        };
        let prompt =
            system_prompt_with_skills(&board, jiff::civil::date(2026, 12, 10), None, &[], None);
        assert!(prompt.contains("Demo"));
        assert!(prompt.contains("/tmp/demo"));
        assert!(prompt.contains("\"items\""));
        // A reviewer judges every list item, so a plan must come with lists.
        assert!(prompt.contains(r#""acceptance": "- how to verify it\n- one list item"#));
        assert!(prompt.contains("one `- ` item per criterion"));
        assert!(prompt.contains("\"existing_key\": null,"));
        // No skill workflow, so the app's saving of `requirements` is not mentioned.
        assert!(!prompt.contains("saved a file"), "{prompt}");
        assert!(!prompt.contains("app saves"), "{prompt}");
        assert!(!prompt.contains("docs/requirements"), "{prompt}");
    }

    #[test]
    fn run_turn_appends_the_message_and_captures_stdout() {
        let planner = SprintPlannerConfig {
            command: Some("sh".to_string()),
            // `_` is $0, so the appended message becomes $1.
            args: Some(vec![
                "-c".to_string(),
                "printf '%s' \"$1\"".to_string(),
                "_".to_string(),
            ]),
            timeout_secs: 5,
            ..SprintPlannerConfig::default()
        };

        let reply = run_turn(&planner, "session", "system", Path::new("."), "hello").expect("turn");
        assert_eq!(reply, "hello");
    }

    #[test]
    fn run_turn_reports_a_non_zero_exit() {
        let planner = SprintPlannerConfig {
            command: Some("sh".to_string()),
            args: Some(vec!["-c".to_string(), "echo boom >&2; exit 3".to_string()]),
            timeout_secs: 5,
            ..SprintPlannerConfig::default()
        };

        let error = run_turn(&planner, "session", "system", Path::new("."), "hello").unwrap_err();
        assert!(matches!(error, PlannerError::Command { ref message, .. } if message == "boom"));
    }

    #[test]
    fn raw_plan_helper_builds_a_plan() {
        let raw = raw_plan(vec![item("x")]);
        assert_eq!(raw.items.len(), 1);
    }

    #[test]
    fn parses_the_requirements_document() {
        let reply = r##"{
            "goal": "ship it",
            "requirements": "# Problem\n\nUsers cannot plan.\n",
            "items": [{"title": "Do the thing"}]
        }"##;

        let plan = parse_plan(reply, 14).expect("plan");
        assert_eq!(
            plan.requirements.as_deref(),
            Some("# Problem\n\nUsers cannot plan.")
        );
    }

    #[test]
    fn blank_requirements_become_none() {
        let plan =
            parse_plan(r#"{"requirements":"   ","items":[{"title":"x"}]}"#, 14).expect("plan");
        assert!(plan.requirements.is_none());
    }

    #[test]
    fn system_prompt_embeds_the_workflow_and_document_contract() {
        let board = Board {
            id: 1,
            slug: "demo".to_string(),
            name: "Demo".to_string(),
            repo_root: Some("/tmp/demo".to_string()),
            workspace_id: None,
            created_at: "2026-12-10T00:00:00Z".to_string(),
            archived_at: None,
        };
        let workflow = SkillWorkflow {
            set: crate::service::skills::SkillSet::MattPocock,
            instructions: "Ask one frontier per round.".to_string(),
        };
        let prompt = system_prompt_with_skills(
            &board,
            jiff::civil::date(2026, 12, 10),
            Some(&workflow),
            &[],
            None,
        );

        assert!(prompt.contains("Matt Pocock skills"));
        assert!(prompt.contains("Ask one frontier per round."));
        assert!(prompt.contains("\"requirements\""));
        assert_eq!(prompt.matches("saved a file").count(), 1, "{prompt}");
        assert_eq!(prompt.matches("app saves").count(), 1, "{prompt}");
        assert_eq!(
            prompt.matches("docs/requirements/<sprint-name>.md").count(),
            1,
            "{prompt}"
        );
        assert!(!prompt.contains("The app writes"), "{prompt}");
    }

    #[test]
    fn a_document_that_cannot_be_written_leaves_nothing_and_keeps_its_name() {
        let repo = tempfile::tempdir().unwrap();
        let dir = requirements_dir(repo.path());
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("sprint-1.md");
        // A directory where the document would go makes the rename fail after the
        // text was written to the temporary file beside it.
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("kept"), "kept").unwrap();

        let error =
            write_whole_file(&target, "# Doc\n", None).expect_err("a directory is in the way");
        assert_eq!(error.kind(), std::io::ErrorKind::IsADirectory);
        assert_eq!(
            std::fs::read_to_string(target.join("kept")).unwrap(),
            "kept"
        );
        let mut left: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["sprint-1.md"], "no temporary or partial file stays");

        // Without the directory the document gets the name that it would have had.
        std::fs::remove_dir_all(&target).unwrap();
        let path = save_requirements_doc(repo.path(), "sprint-1", "# Doc").unwrap();
        assert_eq!(path, target);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "# Doc\n");
    }

    fn file_names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn make_older(dir: &Path, names: &[&str]) {
        let long_ago = SystemTime::now() - ABANDONED_AFTER - Duration::from_secs(1);
        for name in names {
            let file = std::fs::File::options().append(true).open(dir.join(name));
            file.and_then(|file| file.set_modified(long_ago))
                .expect("make it older");
        }
    }

    /// What processes killed while they wrote requirements documents left in the directory is
    /// deleted by the next save, also when that document has another sprint's name. A temporary
    /// file that was written just now may still be written by another process and stays.
    #[test]
    fn a_save_deletes_abandoned_temporary_files_of_any_document() {
        let repo = tempfile::tempdir().unwrap();
        let dir = requirements_dir(repo.path());
        std::fs::create_dir_all(&dir).unwrap();
        let abandoned = [
            "sprint-1.md.aB3dE6.tmp",
            "sprint-1-2.md.Zx9Yw8.tmp",
            "sprint-2.md.r4Nd0m.tmp",
        ];
        let recent = "sprint-1.md.Zx9Yw8.tmp";
        for name in abandoned.into_iter().chain([recent]) {
            std::fs::write(dir.join(name), "half").unwrap();
        }
        make_older(&dir, &abandoned);

        let path = save_requirements_doc(repo.path(), "sprint-2", "# Doc").unwrap();

        assert_eq!(path, dir.join("sprint-2.md"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "# Doc\n");
        assert_eq!(file_names(&dir), ["sprint-1.md.Zx9Yw8.tmp", "sprint-2.md"]);
    }

    /// A save leaves alone the files of the user, also those whose names only look like a
    /// temporary file of the board, and a temporary file that is still being written.
    #[test]
    fn a_save_keeps_user_files_that_only_look_like_temporary_files() {
        let repo = tempfile::tempdir().unwrap();
        let dir = requirements_dir(repo.path());
        std::fs::create_dir_all(&dir).unwrap();
        let being_written = "sprint-1.md.aB3dE6.tmp";
        let kept = [
            "notes.md",
            "sprint-1.md.tmp",
            "sprint-1.md.aB3dE.tmp",
            "sprint-1.md.aB3dE67.tmp",
            "sprint-1.md.aB3d-6.tmp",
            "sprint-1.md.aB3dE6.tmp.bak",
            "other.aB3dE6.tmp",
            "draft.txt.aB3dE6.tmp",
            "my notes.md.aB3dE6.tmp",
            "sprint-.md.aB3dE6.tmp",
            ".md.aB3dE6.tmp",
        ];
        std::fs::write(dir.join(being_written), "half").unwrap();
        for name in kept {
            std::fs::write(dir.join(name), "mine").unwrap();
        }
        make_older(&dir, &kept);

        let path = save_requirements_doc(repo.path(), "sprint-2", "# Doc").unwrap();

        assert_eq!(path, dir.join("sprint-2.md"));
        let mut expected: Vec<String> = std::iter::once(being_written)
            .chain(kept)
            .chain(["sprint-2.md"])
            .map(str::to_string)
            .collect();
        expected.sort();
        assert_eq!(file_names(&dir), expected);
    }

    #[test]
    fn writes_the_requirements_document_with_a_unique_name() {
        let repo = tempfile::tempdir().unwrap();
        let first = save_requirements_doc(repo.path(), "sprint-2026-12-10", "# Doc\n").unwrap();
        assert_eq!(
            first,
            repo.path().join("docs/requirements/sprint-2026-12-10.md")
        );
        assert_eq!(std::fs::read_to_string(&first).unwrap(), "# Doc\n");

        let second = save_requirements_doc(repo.path(), "sprint-2026-12-10", "# Doc two").unwrap();
        assert_eq!(
            second,
            repo.path().join("docs/requirements/sprint-2026-12-10-2.md")
        );
    }

    #[test]
    fn predicts_the_document_path_without_writing() {
        let repo = tempfile::tempdir().unwrap();
        let path = requirements_doc_path(repo.path(), "sprint-1");
        assert_eq!(path, repo.path().join("docs/requirements/sprint-1.md"));
        assert!(!path.exists());

        save_requirements_doc(repo.path(), "sprint-1", "doc").unwrap();
        assert_eq!(
            requirements_doc_path(repo.path(), "sprint-1"),
            repo.path().join("docs/requirements/sprint-1-2.md")
        );
    }

    #[test]
    fn sanitizes_the_document_file_stem() {
        let repo = tempfile::tempdir().unwrap();
        let path = save_requirements_doc(repo.path(), "../sprint 1/../x", "doc").unwrap();
        assert_eq!(path, repo.path().join("docs/requirements/sprint-1-..-x.md"));
    }

    #[test]
    fn claude_turns_switch_from_session_id_to_resume() {
        let config = SprintPlannerConfig {
            backend: Some(PlannerBackend::Claude),
            ..SprintPlannerConfig::default()
        };
        let planner = config.resolve();
        assert_eq!(planner.kind, PlannerKind::Claude);

        let base = planner.expand_args("abc", "system", Path::new("/tmp"));
        let first = claude_turn_args(&base, "abc", false);
        let later = claude_turn_args(&base, "abc", true);
        assert!(
            first
                .windows(2)
                .any(|pair| pair[0] == "--session-id" && pair[1] == "abc")
        );
        assert!(
            later
                .windows(2)
                .any(|pair| pair[0] == "--resume" && pair[1] == "abc")
        );
    }

    #[test]
    fn recognizes_claude_session_errors() {
        assert!(claude_session_exists(
            "Error: Session ID abc is already in use."
        ));
        assert!(claude_session_missing(
            "No conversation found with session ID: abc"
        ));
        assert!(!claude_session_exists("network is down"));
    }

    #[test]
    fn codex_resume_args_keep_config_and_move_sandbox_before_resume() {
        let config = SprintPlannerConfig {
            backend: Some(PlannerBackend::Codex),
            ..SprintPlannerConfig::default()
        };
        let base = config
            .resolve()
            .expand_args("session", "SYSTEM_PROMPT", Path::new("/tmp"));
        let args = codex_resume_args(&base, "thread-1", Path::new("/tmp/codex-out"));

        assert_eq!(args[0], "exec");
        assert_eq!(args[1], "--sandbox");
        assert_eq!(args[2], "read-only");
        assert_eq!(args[3], "resume");
        assert!(args.iter().any(|arg| arg == "thread-1"));
        assert!(
            args.windows(2)
                .any(|pair| pair[0] == "-c" && pair[1] == "developer_instructions=SYSTEM_PROMPT")
        );
        assert!(
            args.windows(2)
                .any(|pair| pair[0] == "-o" && pair[1] == "/tmp/codex-out")
        );
        assert!(!args.iter().any(|arg| arg == "--last"));
    }

    #[test]
    fn codex_resume_falls_back_to_last() {
        let base = vec![
            "exec".to_string(),
            "--skip-git-repo-check".to_string(),
            "--sandbox".to_string(),
            "read-only".to_string(),
        ];
        let args = codex_resume_args(&base, "last", Path::new("/tmp/out"));
        assert!(args.iter().any(|arg| arg == "--last"));
        assert!(!args.iter().any(|arg| arg == "last"));
    }

    #[test]
    fn finds_codex_rollouts_for_the_current_directory() {
        let root = tempfile::tempdir().unwrap();
        let day = root.path().join("2026/12/10");
        std::fs::create_dir_all(&day).unwrap();
        let cwd = root.path().join("repo");
        std::fs::create_dir_all(&cwd).unwrap();

        let write = |name: &str, id: &str, cwd: &Path| {
            let line = format!(
                r#"{{"type":"session_meta","payload":{{"id":"{id}","cwd":"{}"}}}}"#,
                cwd.display()
            );
            std::fs::write(day.join(name), format!("{line}\n")).unwrap();
        };
        write("rollout-a.jsonl", "match", &cwd);
        write(
            "rollout-b.jsonl",
            "other",
            Path::new("/definitely/not/here"),
        );

        let found = find_codex_session_id_in(root.path(), &cwd, SystemTime::UNIX_EPOCH);
        assert_eq!(found.as_deref(), Some("match"));
    }

    #[test]
    fn run_process_reads_stdout_larger_than_a_pipe_buffer() {
        // 200 KB would deadlock the old implementation on any platform.
        let reply = run_process(
            "sh",
            &[
                "-c".to_string(),
                "head -c 200000 /dev/zero | tr '\\0' x".to_string(),
            ],
            Path::new("."),
            "ignored-arg",
            Duration::from_secs(10),
            None,
        )
        .expect("large stdout");

        assert_eq!(reply.len(), 200_000);
    }

    #[test]
    fn run_process_drains_large_stderr_and_still_returns_stdout() {
        let reply = run_process(
            "sh",
            &[
                "-c".to_string(),
                "head -c 200000 /dev/zero >&2; printf ok".to_string(),
            ],
            Path::new("."),
            "ignored-arg",
            Duration::from_secs(10),
            None,
        )
        .expect("large stderr");

        assert_eq!(reply, "ok");
    }

    #[test]
    fn run_process_times_out_a_hung_child() {
        // The child ends successfully after a minute, so a timeout that waited for it would not
        // report Timeout.
        let hung = for_at_most(60, Path::new("."));
        let error = run_process(
            "sh",
            &["-c".to_string(), hung],
            Path::new("."),
            "ignored-arg",
            Duration::from_millis(200),
            None,
        )
        .expect_err("must time out");

        assert!(matches!(error, PlannerError::Timeout(_)));
    }
}
