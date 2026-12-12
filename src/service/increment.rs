//! Sprint Review: the Increment a sprint produced and the feedback it drew.
//!
//! The Scrum Guide only lets work that meets the Definition of Done into the
//! Increment, so Done items whose DoD failed (or was bypassed with `--force`)
//! are listed separately instead of being presented.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, anyhow};
use serde::Serialize;

use crate::config::{Config, SprintReviewConfig};
use crate::domain::{
    Board, DodStatus, EventKind, FinalizeState, GoalProgress, Item, ItemKind, NewItem, Sprint,
    SprintState, Status,
};
use crate::store::Store;

/// Prefix of `external_ref` on backlog items created from review feedback.
pub const FEEDBACK_REF_PREFIX: &str = "review:";

#[derive(Debug, Clone, Serialize)]
pub struct IncrementEntry {
    pub key: String,
    pub title: String,
    pub kind: ItemKind,
    pub points: Option<u32>,
    pub goal_item: bool,
    pub completed_at: Option<String>,
    /// Merged branch and the base-branch commit recorded by finalize.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merge_commit: Option<String>,
    #[serde(skip_serializing_if = "DodStatus::is_empty")]
    pub dod: DodStatus,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExcludedEntry {
    #[serde(flatten)]
    pub entry: IncrementEntry,
    /// Why the item is not part of the Increment.
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct UnfinishedEntry {
    pub key: String,
    pub title: String,
    pub status: Status,
    pub points: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FeedbackEntry {
    pub key: String,
    pub title: String,
    pub status: Status,
}

#[derive(Debug, Clone, Serialize)]
pub struct SprintReview {
    pub sprint: Sprint,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub product_goal: Option<String>,
    pub goal_progress: GoalProgress,
    pub increment: Vec<IncrementEntry>,
    pub increment_points: u32,
    /// Done items that do not meet the Definition of Done.
    pub excluded: Vec<ExcludedEntry>,
    /// Sprint items that are not Done (only while the sprint is active).
    pub unfinished: Vec<UnfinishedEntry>,
    /// Backlog items created from this review's feedback.
    pub feedback: Vec<FeedbackEntry>,
    /// The `sprint/<name>` tag, when it exists.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
}

/// Collect the Sprint Review for `sprint`.
pub fn build_sprint_review(
    store: &Store,
    config: &Config,
    board: &Board,
    sprint: &Sprint,
) -> anyhow::Result<SprintReview> {
    let dod = config.dod_for(&board.slug);
    // Archived Done work still counts as delivered, as in velocity.
    let items = store.list_items_for_sprint(board.id, sprint.id, true)?;

    let mut increment = Vec::new();
    let mut excluded = Vec::new();
    let mut unfinished = Vec::new();
    for item in &items {
        match item.status {
            Status::Done => {
                let entry = increment_entry(store, dod, item)?;
                match exclusion_reason(store, &entry, item)? {
                    Some(reason) => excluded.push(ExcludedEntry { entry, reason }),
                    None => increment.push(entry),
                }
            }
            Status::Cancelled => {}
            _ if item.archived_at.is_some() => {}
            status => unfinished.push(UnfinishedEntry {
                key: item.key.clone(),
                title: item.title.clone(),
                status,
                points: item.points,
            }),
        }
    }
    let increment_points = increment.iter().filter_map(|entry| entry.points).sum();

    let reference = feedback_ref(sprint);
    let feedback = store
        .list_items(
            board.id,
            crate::store::ItemFilter {
                status: None,
                sprint: crate::store::SprintFilter::All,
                include_archived: false,
            },
        )?
        .into_iter()
        .filter(|item| item.external_ref.as_deref() == Some(reference.as_str()))
        .map(|item| FeedbackEntry {
            key: item.key,
            title: item.title,
            status: item.status,
        })
        .collect();

    let goal_progress = sprint
        .goal_progress
        .unwrap_or_else(|| GoalProgress::of(&items));
    let tag = board
        .repo_root
        .as_deref()
        .map(Path::new)
        .and_then(|repo| existing_tag(repo, &tag_name(&config.sprint_review, sprint)));

    Ok(SprintReview {
        sprint: sprint.clone(),
        product_goal: store.active_product_goal(board.id)?.map(|goal| goal.text),
        goal_progress,
        increment,
        increment_points,
        excluded,
        unfinished,
        feedback,
        tag,
    })
}

fn increment_entry(
    store: &Store,
    dod: &crate::config::DodConfig,
    item: &Item,
) -> anyhow::Result<IncrementEntry> {
    let finalize = store
        .finalizes_for_item(item.id)?
        .into_iter()
        .rev()
        .find(|finalize| finalize.state == FinalizeState::Completed);
    Ok(IncrementEntry {
        key: item.key.clone(),
        title: item.title.clone(),
        kind: item.kind,
        points: item.points,
        goal_item: item.goal_item,
        completed_at: item.completed_at.clone(),
        branch: finalize.as_ref().and_then(|f| f.head_ref.clone()),
        merge_commit: finalize.and_then(|f| f.merge_commit),
        dod: super::dod::dod_status(store, dod, item)?,
    })
}

/// A Done item stays out of the Increment when its DoD failed or the gate was
/// bypassed with `--force` on the way to Done.
fn exclusion_reason(
    store: &Store,
    entry: &IncrementEntry,
    item: &Item,
) -> anyhow::Result<Option<String>> {
    let failing: Vec<&str> = entry
        .dod
        .entries
        .iter()
        .filter(|status| status.met() == Some(false))
        .map(|status| status.text.as_str())
        .collect();
    if !failing.is_empty() {
        return Ok(Some(format!(
            "Definition of Done not met: {}",
            failing.join(", ")
        )));
    }
    if entry.dod.is_empty() {
        return Ok(None);
    }
    // Only a bypass during the visit that ended in Done counts.
    let events = store.events_for_item(item.id)?;
    let last_review_entry = events
        .iter()
        .rposition(|event| {
            event.to_status == Some(Status::Review)
                && event.from_status.is_some_and(|from| from != Status::Review)
        })
        .unwrap_or(0);
    if events[last_review_entry..]
        .iter()
        .any(|event| event.is(EventKind::DodBypassed))
    {
        return Ok(Some(
            "accepted with --force; the Definition of Done was not checked".to_string(),
        ));
    }
    Ok(None)
}

pub fn feedback_ref(sprint: &Sprint) -> String {
    format!("{FEEDBACK_REF_PREFIX}{}", sprint.name)
}

/// Turn one piece of Sprint Review feedback into a Product Backlog item.
pub fn add_feedback(
    store: &mut Store,
    board: &Board,
    sprint: &Sprint,
    text: &str,
) -> anyhow::Result<Item> {
    let text = text.trim();
    if text.is_empty() {
        return Err(anyhow!("feedback must not be empty"));
    }
    let title: String = if text.chars().count() > 100 {
        text.chars().take(97).collect::<String>() + "..."
    } else {
        text.lines().next().unwrap_or(text).to_string()
    };
    let new = NewItem {
        kind: ItemKind::Story,
        title,
        description: Some(format!(
            "Feedback from the Sprint Review of {}:\n\n{text}",
            sprint.name
        )),
        acceptance: None,
        priority: 3,
        points: None,
        labels: vec!["feedback".to_string()],
        external_ref: Some(feedback_ref(sprint)),
        workspace_id: None,
        pane_id: None,
        tab_id: None,
        agent_name: None,
        due_on: None,
        estimate_minutes: None,
        spent_minutes: None,
        goal_item: false,
    };
    Ok(store.create_item(board.id, &new, None)?)
}

pub fn render_sprint_review_markdown(review: &SprintReview) -> String {
    let sprint = &review.sprint;
    let mut out = format!("# Sprint Review · {}\n\n", sprint.name);
    out.push_str(&format!(
        "- Dates: {} → {} ({})\n",
        sprint.starts_on, sprint.ends_on, sprint.state
    ));
    if let Some(goal) = &review.product_goal {
        out.push_str(&format!("- Product Goal: {goal}\n"));
    }
    if let Some(goal) = &sprint.goal {
        out.push_str(&format!("- Sprint Goal: {goal}\n"));
    }
    if review.goal_progress.total > 0 {
        out.push_str(&format!(
            "- Goal items done: {}/{}\n",
            review.goal_progress.done, review.goal_progress.total
        ));
    }
    if let Some(outcome) = sprint.goal_met {
        let note = sprint
            .goal_note
            .as_deref()
            .map(|note| format!(" — {note}"))
            .unwrap_or_default();
        out.push_str(&format!("- Goal outcome: {}{note}\n", outcome.label()));
    }
    if let Some(tag) = &review.tag {
        out.push_str(&format!("- Increment tag: `{tag}`\n"));
    }

    out.push_str(&format!(
        "\n## Increment\n\n{} item(s), {} points meet the Definition of Done.\n\n",
        review.increment.len(),
        review.increment_points
    ));
    if review.increment.is_empty() {
        out.push_str("_Nothing meets the Definition of Done yet._\n");
    }
    for entry in &review.increment {
        out.push_str(&entry_line(entry));
        for status in &entry.dod.entries {
            out.push_str(&format!("  - {} {}\n", status.mark(), status.text));
        }
    }

    if !review.excluded.is_empty() {
        out.push_str(
            "\n## Not in the Increment\n\nDone, but not meeting the Definition of Done; \
             these must not be presented as part of the Increment.\n\n",
        );
        for excluded in &review.excluded {
            out.push_str(&entry_line(&excluded.entry));
            out.push_str(&format!("  - {}\n", excluded.reason));
        }
    }

    if !review.unfinished.is_empty() {
        out.push_str("\n## Not done\n\n");
        for item in &review.unfinished {
            let points = item
                .points
                .map(|points| format!(" ({points} pts)"))
                .unwrap_or_default();
            out.push_str(&format!(
                "- {} {} — {}{points}\n",
                item.key,
                item.title,
                item.status.label()
            ));
        }
    }

    out.push_str("\n## Feedback\n\n");
    if review.feedback.is_empty() {
        out.push_str(
            "_None recorded. Add it with `sprint review --feedback \"...\"`; each entry becomes a Product Backlog item._\n",
        );
    }
    for item in &review.feedback {
        out.push_str(&format!(
            "- {} {} — {}\n",
            item.key,
            item.title,
            item.status.label()
        ));
    }
    out
}

fn entry_line(entry: &IncrementEntry) -> String {
    let points = entry
        .points
        .map(|points| format!(" ({points} pts)"))
        .unwrap_or_default();
    let goal = if entry.goal_item { " ◎" } else { "" };
    let merge = match (&entry.branch, &entry.merge_commit) {
        (Some(branch), Some(commit)) => format!(" · merged `{branch}` @ `{}`", short(commit)),
        (Some(branch), None) => format!(" · merged `{branch}`"),
        (None, Some(commit)) => format!(" · `{}`", short(commit)),
        (None, None) => String::new(),
    };
    format!("- **{}** {}{points}{goal}{merge}\n", entry.key, entry.title)
}

fn short(commit: &str) -> &str {
    commit.get(..12).unwrap_or(commit)
}

/// Default location of the review document.
pub fn review_doc_path(board: &Board, sprint: &Sprint) -> Option<PathBuf> {
    let root = PathBuf::from(board.repo_root.as_deref()?);
    root.is_dir().then(|| {
        root.join("docs/review")
            .join(format!("{}.md", file_stem(&sprint.name)))
    })
}

fn file_stem(name: &str) -> String {
    let stem: String = name
        .trim()
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.') {
                character
            } else {
                '-'
            }
        })
        .collect();
    let stem = stem.trim_matches(|c| c == '-' || c == '.').to_string();
    if stem.is_empty() {
        "sprint".to_string()
    } else {
        stem
    }
}

/// `sprint/<name>` (prefix configurable), restricted to safe ref characters.
pub fn tag_name(config: &SprintReviewConfig, sprint: &Sprint) -> String {
    format!("{}{}", config.tag_prefix(), file_stem(&sprint.name))
}

fn existing_tag(repo: &Path, tag: &str) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["rev-parse", "--verify", "--quiet"])
        .arg(format!("refs/tags/{tag}"))
        .output()
        .ok()?;
    output.status.success().then(|| tag.to_string())
}

/// Tag the Increment on the base branch when a sprint closes.
///
/// Returns the tag name, or `None` when tagging is disabled. The base branch is
/// `[finalize] base_branch`, else the repository's current branch.
pub fn tag_increment(
    config: &Config,
    board: &Board,
    sprint: &Sprint,
) -> anyhow::Result<Option<String>> {
    if !config.sprint_review.tag || sprint.state != SprintState::Closed {
        return Ok(None);
    }
    let repo = board
        .repo_root
        .as_deref()
        .map(PathBuf::from)
        .filter(|path| path.is_dir())
        .ok_or_else(|| anyhow!("board {} has no repository to tag", board.slug))?;
    let base = match config.finalize.base_branch() {
        Some(base) => base.to_string(),
        None => git(&repo, &["rev-parse", "--abbrev-ref", "HEAD"])?,
    };
    let tag = tag_name(&config.sprint_review, sprint);
    if existing_tag(&repo, &tag).is_some() {
        return Err(anyhow!("tag {tag} already exists; leaving it unchanged"));
    }
    let message = match &sprint.goal {
        Some(goal) => format!("Sprint {} increment\n\nSprint Goal: {goal}", sprint.name),
        None => format!("Sprint {} increment", sprint.name),
    };
    git(&repo, &["tag", "-a", &tag, &base, "-m", &message])
        .with_context(|| format!("tag {base} as {tag}"))?;
    Ok(Some(tag))
}

fn git(repo: &Path, args: &[&str]) -> anyhow::Result<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .context("run git")?;
    if !output.status.success() {
        return Err(anyhow!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::DodConfig;
    use crate::domain::{DodItem, Enforce};
    use crate::service::moves::{MoveOptions, move_one};

    fn new_item(title: &str, points: u32) -> NewItem {
        NewItem {
            kind: ItemKind::Task,
            title: title.to_string(),
            description: None,
            acceptance: None,
            priority: 3,
            points: Some(points),
            labels: vec![],
            external_ref: None,
            workspace_id: None,
            pane_id: None,
            tab_id: None,
            agent_name: None,
            due_on: None,
            estimate_minutes: None,
            spent_minutes: None,
            goal_item: false,
        }
    }

    #[test]
    fn excludes_done_work_that_fails_or_bypasses_the_dod() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut store = Store::open_in_memory().expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", Some(dir.path()))
            .expect("board");
        let sprint = store
            .start_sprint(board.id, "s1", 7, Some("ship"))
            .expect("sprint");
        let config = Config {
            dod: DodConfig {
                items: vec![DodItem {
                    text: "marker".to_string(),
                    check: Some("test -f ok".to_string()),
                }],
                enforce: Enforce::Warn,
                timeout_secs: Some(10),
            },
            ..Config::default()
        };
        let offline = MoveOptions {
            force: false,
            skip_herdr: true,
        };
        let mut keys = Vec::new();
        for (title, points) in [("good", 3), ("bad", 2), ("forced", 1), ("open", 5)] {
            let item = store
                .create_item(board.id, &new_item(title, points), Some(sprint.id))
                .expect("item");
            keys.push(item.key);
        }
        for key in &keys[..3] {
            for status in [Status::Ready, Status::InProgress, Status::Review] {
                store.move_item(board.id, key, status).expect("move");
            }
        }
        std::fs::write(dir.path().join("ok"), "").expect("marker");
        move_one(&mut store, &board, &config, &keys[0], Status::Done, offline).expect("good");
        std::fs::remove_file(dir.path().join("ok")).expect("rm");
        move_one(&mut store, &board, &config, &keys[1], Status::Done, offline).expect("bad");
        move_one(
            &mut store,
            &board,
            &config,
            &keys[2],
            Status::Done,
            MoveOptions {
                force: true,
                skip_herdr: true,
            },
        )
        .expect("forced");
        let sprint = store.sprint_by_id(sprint.id).unwrap().unwrap();
        add_feedback(&mut store, &board, &sprint, "Users want dark mode").expect("feedback");

        let review = build_sprint_review(&store, &config, &board, &sprint).expect("review");
        assert_eq!(review.increment.len(), 1);
        assert_eq!(review.increment[0].key, keys[0]);
        assert_eq!(review.increment_points, 3);
        assert_eq!(review.excluded.len(), 2);
        assert!(review.excluded[0].reason.contains("marker"));
        assert!(review.excluded[1].reason.contains("--force"));
        assert_eq!(review.unfinished.len(), 1);
        assert_eq!(review.feedback.len(), 1);

        let markdown = render_sprint_review_markdown(&review);
        assert!(markdown.contains("## Increment"));
        assert!(markdown.contains("## Not in the Increment"));
        assert!(markdown.contains("Users want dark mode"));
    }

    #[test]
    fn tag_names_are_ref_safe() {
        let config = SprintReviewConfig::default();
        let mut sprint = Sprint {
            id: 1,
            board_id: 1,
            name: "Sprint 12: login".to_string(),
            goal: None,
            starts_on: "2026-12-01".to_string(),
            ends_on: "2026-12-14".to_string(),
            state: SprintState::Closed,
            velocity_points: None,
            created_at: String::new(),
            closed_at: None,
            requirements_path: None,
            capacity_points: None,
            committed_points: None,
            goal_met: None,
            goal_note: None,
            goal_progress: None,
            cancel_reason: None,
            scope_added_points: None,
            scope_removed_points: None,
            review_held_at: None,
            retro_held_at: None,
        };
        assert_eq!(tag_name(&config, &sprint), "sprint/Sprint-12--login");
        sprint.name = "..".to_string();
        assert_eq!(tag_name(&config, &sprint), "sprint/sprint");
    }
}
