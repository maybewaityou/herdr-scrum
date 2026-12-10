use std::path::Path;
use std::process::{Command, Stdio};
use std::str::FromStr;
use std::time::{Duration, Instant};

use chrono::NaiveDate;

use crate::config::SprintPlannerConfig;
use crate::domain::{Board, ItemKind, NewItem};
use crate::service::skills::SkillWorkflow;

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

/// One work item proposed by the planner, already validated and normalized.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SprintPlanItem {
    pub kind: ItemKind,
    pub title: String,
    pub description: Option<String>,
    pub acceptance: Option<String>,
    pub priority: u8,
    pub points: Option<u32>,
    pub labels: Vec<String>,
}

impl SprintPlanItem {
    pub fn to_new_item(&self) -> NewItem {
        NewItem {
            kind: self.kind,
            title: self.title.clone(),
            description: self.description.clone(),
            acceptance: self.acceptance.clone(),
            priority: self.priority,
            points: self.points,
            labels: self.labels.clone(),
            workspace_id: None,
            pane_id: None,
            tab_id: None,
            agent_name: None,
        }
    }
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
}

impl SprintPlan {
    pub fn total_points(&self) -> u32 {
        self.items.iter().filter_map(|item| item.points).sum()
    }
}

/// The planner's instructions. The JSON contract must stay in sync with
/// [`parse_plan`] and the preview UI. When `workflow` is present, its skill
/// instructions are embedded and the contract asks for `requirements`.
pub fn system_prompt_with_skills(
    board: &Board,
    today: NaiveDate,
    workflow: Option<&SkillWorkflow>,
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
- Use kind story/task/bug/spike, priority 1 (highest) to 5 (lowest), and Fibonacci story points.
- Do not invent unrelated work, and do not write code.
"#,
        board = board.name,
        repo = repo,
        today = today,
    );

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
- Do not tell the user you saved a file; the app saves it when they accept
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

    prompt.push_str(&format!(
        r#"
When the user asks for the final plan, reply with ONLY a JSON object. No markdown fences, no prose:
{{
  "goal": "one sentence sprint goal",
  "days": 14,{requirements_field}
  "items": [
    {{
      "title": "short imperative title",
      "kind": "story|task|bug|spike",
      "priority": 1,
      "points": 3,
      "labels": ["area"],
      "description": "what to do",
      "acceptance": "how to verify"
    }}
  ]
}}"#
    ));

    if workflow.is_some() {
        prompt.push_str(&format!(
            "\n\nThe app writes `requirements` to `{REQUIREMENTS_DIR}/<sprint-name>.md` in the repository."
        ));
    }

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
    labels: Vec<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    acceptance: Option<String>,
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
    if !(1..=90).contains(&days) {
        return Err(PlannerError::Parse(format!(
            "sprint days must be 1..=90, got {days}"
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

        items.push(SprintPlanItem {
            kind,
            title: title.to_string(),
            description,
            acceptance,
            priority,
            points: item.points,
            labels,
        });
    }

    let requirements = clean_document(raw.requirements.as_deref().unwrap_or(""))?;

    Ok(SprintPlan {
        goal,
        days,
        items,
        requirements,
    })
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

/// Write an accepted requirements document under `<repo>/docs/requirements/`.
///
/// The sprint name becomes the file stem. If a document with that name already
/// exists, a numeric suffix keeps earlier sprints intact. Returns the written
/// path.
pub fn save_requirements_doc(
    repo_root: &Path,
    sprint_name: &str,
    document: &str,
) -> Result<std::path::PathBuf, PlannerError> {
    let dir = repo_root.join(REQUIREMENTS_DIR);
    std::fs::create_dir_all(&dir).map_err(|source| PlannerError::SaveDoc {
        path: dir.display().to_string(),
        source,
    })?;

    let stem = sanitize_file_stem(sprint_name);
    let mut path = dir.join(format!("{stem}.md"));
    let mut suffix = 2;
    while path.exists() {
        path = dir.join(format!("{stem}-{suffix}.md"));
        suffix += 1;
    }

    let mut contents = document.trim().to_string();
    contents.push('\n');
    std::fs::write(&path, contents).map_err(|source| PlannerError::SaveDoc {
        path: path.display().to_string(),
        source,
    })?;
    Ok(path)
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

fn extract_json(text: &str) -> Option<&str> {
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

/// Run one planner turn and return the assistant's stdout.
///
/// The process is polled instead of blocking forever, so a hung agent cannot
/// leave the TUI stuck in "thinking".
pub fn run_turn(
    planner: &SprintPlannerConfig,
    session: &str,
    system: &str,
    cwd: &Path,
    message: &str,
) -> Result<String, PlannerError> {
    let args = planner.expand_args(session, system, cwd);
    let mut command = Command::new(&planner.command);
    command
        .args(&args)
        .arg(message)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = command.spawn().map_err(|source| PlannerError::Spawn {
        command: planner.command.clone(),
        source,
    })?;

    let timeout = planner.timeout();
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(PlannerError::Timeout(timeout.as_secs()));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(source) => {
                return Err(PlannerError::Spawn {
                    command: planner.command.clone(),
                    source,
                });
            }
        }
    };

    let output = child
        .wait_with_output()
        .map_err(|source| PlannerError::Spawn {
            command: planner.command.clone(),
            source,
        })?;

    if !status.success() {
        return Err(PlannerError::Command {
            status: status.to_string(),
            message: truncate(&String::from_utf8_lossy(&output.stderr), 800),
        });
    }

    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if text.is_empty() {
        return Err(PlannerError::Empty);
    }
    Ok(text)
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
    use crate::domain::ItemKind;

    fn item(title: &str) -> RawItem {
        RawItem {
            title: title.to_string(),
            kind: None,
            priority: None,
            points: None,
            labels: Vec::new(),
            description: None,
            acceptance: None,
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
            system_prompt_with_skills(&board, NaiveDate::from_ymd_opt(2026, 12, 10).unwrap(), None);
        assert!(prompt.contains("Demo"));
        assert!(prompt.contains("/tmp/demo"));
        assert!(prompt.contains("\"items\""));
    }

    #[test]
    fn run_turn_appends_the_message_and_captures_stdout() {
        let planner = SprintPlannerConfig {
            command: "sh".to_string(),
            // `_` is $0, so the appended message becomes $1.
            args: vec![
                "-c".to_string(),
                "printf '%s' \"$1\"".to_string(),
                "_".to_string(),
            ],
            timeout_secs: 5,
            skills: crate::config::SkillsMode::Auto,
        };

        let reply = run_turn(&planner, "session", "system", Path::new("."), "hello").expect("turn");
        assert_eq!(reply, "hello");
    }

    #[test]
    fn run_turn_reports_a_non_zero_exit() {
        let planner = SprintPlannerConfig {
            command: "sh".to_string(),
            args: vec!["-c".to_string(), "echo boom >&2; exit 3".to_string()],
            timeout_secs: 5,
            skills: crate::config::SkillsMode::Auto,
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
            NaiveDate::from_ymd_opt(2026, 12, 10).unwrap(),
            Some(&workflow),
        );

        assert!(prompt.contains("Matt Pocock skills"));
        assert!(prompt.contains("Ask one frontier per round."));
        assert!(prompt.contains("\"requirements\""));
        assert!(prompt.contains("docs/requirements/<sprint-name>.md"));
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
    fn sanitizes_the_document_file_stem() {
        let repo = tempfile::tempdir().unwrap();
        let path = save_requirements_doc(repo.path(), "../sprint 1/../x", "doc").unwrap();
        assert_eq!(path, repo.path().join("docs/requirements/sprint-1-..-x.md"));
    }
}
