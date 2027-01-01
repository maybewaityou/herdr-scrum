//! Sprint Review: the Increment a sprint produced and the feedback it drew.
//!
//! The Scrum Guide only lets work that meets the Definition of Done into the
//! Increment, so Done items whose DoD failed (or was bypassed with `--force`)
//! are listed separately instead of being presented.

use std::collections::HashSet;
use std::fmt::Display;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, anyhow};
use serde::Serialize;

use crate::config::{Config, SprintReviewConfig};
use crate::domain::{
    Board, DodStatus, EventKind, FinalizeState, FollowUp, GoalOutcome, GoalProgress, Item,
    ItemKind, Message, NewItem, ScrumEvent, Sprint, SprintState, Status, Wording, hanging,
};
use crate::process;
use crate::store::{ItemFilter, SprintFilter, Store};

use super::sprint_events::{DocumentOutcome, write_document};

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
    pub reason: Message,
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
    /// What agents left for later on the items of the sprint. The document lists those
    /// that nobody has decided about.
    pub follow_ups: Vec<FollowUp>,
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
        // As on the board: an item in Review is in Blocked while one of its agents waits.
        match item.column() {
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

    let feedback = review_feedback_items(store, board.id, sprint)?
        .into_iter()
        .map(|item| {
            let status = item.column();
            FeedbackEntry {
                key: item.key,
                title: item.title,
                status,
            }
        })
        .collect();

    let keys: HashSet<&str> = items.iter().map(|item| item.key.as_str()).collect();
    let mut follow_ups = store.follow_ups(board.id)?;
    follow_ups.retain(|follow_up| keys.contains(follow_up.item.as_str()));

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
        follow_ups,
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
) -> anyhow::Result<Option<Message>> {
    let failing: Vec<&str> = entry
        .dod
        .entries
        .iter()
        .filter(|status| status.met() == Some(false))
        .map(|status| status.text.as_str())
        .collect();
    if !failing.is_empty() {
        return Ok(Some(Message::new(
            "Definition of Done not met: {}",
            [failing.join(", ")],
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
        return Ok(Some(Message::new(
            "accepted with --force; the Definition of Done was not checked",
            [],
        )));
    }
    Ok(None)
}

pub fn feedback_ref(sprint: &Sprint) -> String {
    format!("{FEEDBACK_REF_PREFIX}{}", sprint.name)
}

/// The items that feedback of `sprint`'s review put into the Product Backlog.
fn review_feedback_items(
    store: &Store,
    board_id: i64,
    sprint: &Sprint,
) -> anyhow::Result<Vec<Item>> {
    let reference = feedback_ref(sprint);
    Ok(store
        .list_items(
            board_id,
            ItemFilter {
                status: None,
                sprint: SprintFilter::All,
                include_archived: false,
            },
        )?
        .into_iter()
        .filter(|item| item.external_ref.as_deref() == Some(reference.as_str()))
        .collect())
}

fn feedback_item(sprint: &Sprint, text: &str) -> anyhow::Result<NewItem> {
    let text = text.trim();
    if text.is_empty() {
        return Err(anyhow!("feedback must not be empty"));
    }
    Ok(NewItem {
        kind: ItemKind::Story,
        title: NewItem::title_of(text),
        description: Some(format!(
            "Feedback from the Sprint Review of {}:\n\n{text}",
            sprint.name
        )),
        acceptance: None,
        priority: 3,
        points: None,
        difficulty: None,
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
        machine: None,
    })
}

/// Turn one piece of Sprint Review feedback into a Product Backlog item. A piece that is in
/// the backlog already is returned as it is.
pub fn add_feedback(
    store: &mut Store,
    board: &Board,
    sprint: &Sprint,
    text: &str,
) -> anyhow::Result<Item> {
    let new = feedback_item(sprint, text)?;
    let description = new.description.as_deref();
    if let Some(existing) = review_feedback_items(store, board.id, sprint)?
        .into_iter()
        .find(|item| item.description.as_deref() == description)
    {
        return Ok(existing);
    }
    let mut created = store.create_backlog_items(board.id, &[new])?;
    created
        .pop()
        .ok_or_else(|| anyhow!("feedback was not stored"))
}

/// The new feedback items of `texts`, skipping the pieces that are in the backlog already and
/// the repeats within `texts`.
fn new_feedback_items(
    store: &Store,
    board_id: i64,
    sprint: &Sprint,
    texts: &[String],
) -> anyhow::Result<Vec<NewItem>> {
    let mut known: Vec<String> = review_feedback_items(store, board_id, sprint)?
        .into_iter()
        .filter_map(|item| item.description)
        .collect();
    let mut items = Vec::new();
    for text in texts {
        let new = feedback_item(sprint, text)?;
        let description = new.description.clone().unwrap_or_default();
        if known.contains(&description) {
            continue;
        }
        known.push(description);
        items.push(new);
    }
    Ok(items)
}

/// Add feedback of several pieces to the Product Backlog, all or nothing.
pub fn add_feedback_batch(
    store: &mut Store,
    board: &Board,
    sprint: &Sprint,
    texts: &[String],
) -> anyhow::Result<Vec<Item>> {
    let items = new_feedback_items(store, board.id, sprint, texts)?;
    Ok(store.create_backlog_items(board.id, &items)?)
}

/// What writing the Sprint Review document wrote on the board.
#[derive(Debug, Clone)]
pub struct ReviewWritten {
    pub outcome: DocumentOutcome,
    pub created: Vec<Item>,
}

/// Write the Sprint Review document, putting its new feedback into the Product Backlog in the
/// same operation: if either cannot be written, neither stays.
pub fn write_sprint_review(
    store: &mut Store,
    config: &Config,
    board: &Board,
    sprint: &Sprint,
    feedback: &[String],
    path: &Path,
    overwrite: bool,
) -> anyhow::Result<ReviewWritten> {
    let items = new_feedback_items(store, board.id, sprint, feedback)?;
    let written = write_document(
        store,
        sprint,
        ScrumEvent::SprintReview,
        path,
        overwrite,
        items,
        |store| {
            let review = build_sprint_review(store, config, board, sprint)?;
            Ok(render_sprint_review_markdown(&review))
        },
    )?;
    let created = if written.outcome == DocumentOutcome::Kept {
        // The document was kept; feedback is an addition to the backlog of its own.
        add_feedback_batch(store, board, sprint, feedback)?
    } else {
        written.created
    };
    Ok(ReviewWritten {
        outcome: written.outcome,
        created,
    })
}

pub fn render_sprint_review_markdown(review: &SprintReview) -> String {
    render_sprint_review(review, Wording::ENGLISH)
}

/// The document as Markdown. What the human wrote stays as it is.
pub fn render_sprint_review(review: &SprintReview, words: Wording) -> String {
    let sprint = &review.sprint;
    let mut out = format!(
        "# {} · {}\n\n",
        words.say("Sprint Review", &[]),
        sprint.name
    );
    let mut fact = |template, values: &[&dyn Display]| {
        out.push_str(&format!("- {}\n", words.say(template, values)));
    };
    let state = words.say(sprint.state.as_str(), &[]);
    let dates: [&dyn Display; 3] = [&sprint.starts_on, &sprint.ends_on, &state];
    fact("Dates: {} → {} ({})", &dates);
    if let Some(goal) = &review.product_goal {
        fact("Product Goal: {}", &[goal]);
    }
    if let Some(goal) = &sprint.goal {
        fact("Sprint Goal: {}", &[goal]);
    }
    let GoalProgress { done, total } = review.goal_progress;
    if total > 0 {
        fact("Goal items done: {}/{}", &[&done, &total]);
    }
    if let Some(outcome) = sprint.goal_met {
        let outcome = goal_outcome(outcome, sprint.goal_note.as_deref(), words);
        fact("Goal outcome: {}", &[&outcome]);
    }
    if let Some(tag) = &review.tag {
        fact("Increment tag: `{}`", &[tag]);
    }

    let count = review.increment.len();
    out.push_str(&format!(
        "\n## {}\n\n{}\n\n",
        words.say("Increment", &[]),
        words.say(
            "{} item(s), {} points meet the Definition of Done.",
            &[&count, &review.increment_points]
        )
    ));
    if review.increment.is_empty() {
        let none = words.say("Nothing meets the Definition of Done yet.", &[]);
        out.push_str(&format!("_{none}_\n"));
    }
    for entry in &review.increment {
        out.push_str(&entry_line(entry, words));
        for status in &entry.dod.entries {
            out.push_str(&format!("  - {} {}\n", status.mark(), status.text));
        }
    }

    if !review.excluded.is_empty() {
        out.push_str(&format!(
            "\n## {}\n\n{}\n\n",
            words.say("Not in the Increment", &[]),
            words.say(
                "Done, but not meeting the Definition of Done; \
                 these must not be presented as part of the Increment.",
                &[]
            )
        ));
        for excluded in &review.excluded {
            out.push_str(&entry_line(&excluded.entry, words));
            out.push_str(&format!("  - {}\n", words.message(&excluded.reason)));
        }
    }

    let status = |status: Status| words.say(status.label(), &[]);
    if !review.unfinished.is_empty() {
        out.push_str(&format!("\n## {}\n\n", words.say("Not done", &[])));
        for item in &review.unfinished {
            out.push_str(&format!(
                "- {} {} — {}{}\n",
                item.key,
                item.title,
                status(item.status),
                points_suffix(item.points, words)
            ));
        }
    }

    out.push_str(&format!("\n## {}\n\n", words.say("Feedback", &[])));
    if review.feedback.is_empty() {
        let none = words.say(
            "None recorded. Add it with `sprint review --feedback \"...\"`; \
             each entry becomes a Product Backlog item.",
            &[],
        );
        out.push_str(&format!("_{none}_\n"));
    }
    for item in &review.feedback {
        out.push_str(&format!(
            "- {} {} — {}\n",
            item.key,
            item.title,
            status(item.status)
        ));
    }
    out.push_str(&follow_up_section(&review.follow_ups, words));
    out
}

/// What the human still has to decide about, and how much of it they have dealt with.
/// Nothing if no agent left anything.
fn follow_up_section(follow_ups: &[FollowUp], words: Wording) -> String {
    if follow_ups.is_empty() {
        return String::new();
    }
    let (open, settled): (Vec<_>, Vec<_>) = follow_ups.iter().partition(|it| it.is_open());
    let counts: [&dyn Display; 2] = [&open.len(), &settled.len()];
    let mut out = format!(
        "\n## {}\n\n{}\n",
        words.say("Follow-ups", &[]),
        words.say("{} open, {} dealt with.", &counts)
    );
    if !open.is_empty() {
        out.push('\n');
    }
    for follow_up in open {
        let text = hanging(&follow_up.text, 2);
        let author = follow_up.author(words);
        out.push_str(&format!("- {} {text} — {author}\n", follow_up.item));
    }
    out
}

/// Whether the Sprint Goal was met, and what the human noted about that.
pub(super) fn goal_outcome(outcome: GoalOutcome, note: Option<&str>, words: Wording) -> String {
    let outcome = words.say(outcome.label(), &[]);
    let note = note.map(|note| format!(" — {note}"));
    outcome + &note.unwrap_or_default()
}

/// ` (3 pts)`, or nothing without an estimate.
pub(super) fn points_suffix(points: Option<u32>, words: Wording) -> String {
    let points = points.map(|points| words.say(" ({} pts)", &[&points]));
    points.unwrap_or_default()
}

fn entry_line(entry: &IncrementEntry, words: Wording) -> String {
    let points = points_suffix(entry.points, words);
    let goal = if entry.goal_item { " ◎" } else { "" };
    let merge = match (&entry.branch, &entry.merge_commit) {
        (Some(branch), Some(commit)) => {
            words.say(" · merged `{}` @ `{}`", &[branch, &short(commit)])
        }
        (Some(branch), None) => words.say(" · merged `{}`", &[branch]),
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
    super::sprint_events::file_stem(name, &['-', '_', '.'])
}

/// `sprint/<name>` (prefix configurable), restricted to safe ref characters.
pub fn tag_name(config: &SprintReviewConfig, sprint: &Sprint) -> String {
    format!("{}{}", config.tag_prefix(), file_stem(&sprint.name))
}

fn existing_tag(repo: &Path, tag: &str) -> Option<String> {
    let output = process::output(
        Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["rev-parse", "--verify", "--quiet"])
            .arg(format!("refs/tags/{tag}")),
    )
    .ok()?;
    output.status.success().then(|| tag.to_string())
}

/// Tag the Increment on the base branch when a sprint closes.
///
/// Returns the tag name, or `None` when tagging is disabled. The base branch is
/// the board's configured one, else the repository's current branch.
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
    let base = match config.base_branch_for(&board.slug) {
        Some(base) => base,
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
    let output =
        process::output(Command::new("git").arg("-C").arg(repo).args(args)).context("run git")?;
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
    use crate::domain::{AgentStatus, DodItem, Enforce};
    use crate::service::moves::{MoveOptions, move_one};
    use crate::store::{AgentStateUpdate, NewReport};

    fn new_item(title: &str, points: u32) -> NewItem {
        NewItem {
            kind: ItemKind::Task,
            title: title.to_string(),
            description: None,
            acceptance: None,
            priority: 3,
            points: Some(points),
            difficulty: None,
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
            machine: None,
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
                max_running: None,
            },
            ..Config::default()
        };
        let offline = MoveOptions {
            skip_herdr: true,
            ..MoveOptions::default()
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
                ..offline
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
        let reason = |index: usize| review.excluded[index].reason.to_string();
        assert!(reason(0).contains("marker"));
        assert!(reason(1).contains("--force"));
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

    #[test]
    fn the_document_lists_the_open_follow_ups_of_the_sprint() {
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", None).unwrap();
        let sprint = store.start_sprint(board.id, "s1", 7, None).unwrap();
        let config = Config::default();
        let document = |store: &Store| {
            let review = build_sprint_review(store, &config, &board, &sprint).unwrap();
            render_sprint_review_markdown(&review)
        };
        // One in the sprint, and one that is not.
        for (title, sprint_id) in [("upload", Some(sprint.id)), ("elsewhere", None)] {
            let new = new_item(title, 1);
            let key = store.create_item(board.id, &new, sprint_id).unwrap().key;
            for status in [Status::Ready, Status::InProgress] {
                store.move_item(board.id, &key, status).unwrap();
            }
        }
        assert!(!document(&store).contains("Follow-ups"));
        for key in ["S-1", "S-2"] {
            let report = NewReport {
                summary: "done",
                follow_ups: &["no limit\nfor retries", "slow"].map(|it| format!("{key}: {it}")),
            };
            store
                .report_completion(board.id, key, report, None)
                .unwrap();
        }

        let written = document(&store);
        let section = "\n## Follow-ups\n\n2 open, 0 dealt with.\n\n\
                       - S-1 S-1: no limit\n  for retries — Completion Report\n\
                       - S-1 S-1: slow — Completion Report\n";
        assert!(written.ends_with(section), "{written}");

        for follow_up in store.follow_ups(board.id).unwrap() {
            store.dismiss_follow_up(board.id, follow_up.id).unwrap();
        }
        let written = document(&store);
        let section = "\n## Follow-ups\n\n0 open, 2 dealt with.\n";
        assert!(written.ends_with(section), "{written}");
    }

    #[test]
    fn feedback_of_several_lines_has_its_first_one_as_the_title() {
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", None).unwrap();
        let sprint = store.start_sprint(board.id, "s1", 7, None).unwrap();
        let text = format!("make it faster\n{}", "x".repeat(200));
        let item = add_feedback(&mut store, &board, &sprint, &text).unwrap();
        assert_eq!(item.title, "make it faster");
        assert!(item.description.unwrap().contains(&text));
    }

    /// The status shown is the column of the board: Blocked while an agent waits in Review.
    #[test]
    fn the_status_of_an_unfinished_or_feedback_item_follows_its_column() {
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", None).unwrap();
        let sprint = store.start_sprint(board.id, "s1", 7, None).unwrap();
        let item = store
            .create_item(board.id, &new_item("open", 5), Some(sprint.id))
            .expect("item");
        let feedback =
            add_feedback(&mut store, &board, &sprint, "users want dark mode").expect("feedback");
        let prepare = |store: &mut Store, item: &Item, pane: &str| {
            store.move_item(board.id, &item.key, Status::Ready).unwrap();
            store
                .start_item_link(
                    board.id,
                    &item.key,
                    "w9",
                    pane,
                    None,
                    &format!("agent-{pane}"),
                )
                .expect("start link");
            store
                .move_item(board.id, &item.key, Status::Review)
                .unwrap();
        };
        prepare(&mut store, &item, "w9:p1");
        prepare(&mut store, &feedback, "w9:p2");
        let live = ["w9:p1", "w9:p2"].map(|pane| AgentStateUpdate {
            pane_id: Some(pane.to_string()),
            agent_name: None,
            status: AgentStatus::Blocked,
        });
        store.apply_agent_states(board.id, &live).expect("sync");
        for item in [&item, &feedback] {
            let waiting = store.get_item(board.id, &item.key).unwrap().unwrap();
            assert_eq!(
                (waiting.status, waiting.column()),
                (Status::Review, Status::Blocked)
            );
        }

        let review =
            build_sprint_review(&store, &Config::default(), &board, &sprint).expect("review");
        assert_eq!(review.unfinished[0].status, Status::Blocked);
        assert_eq!(review.feedback[0].status, Status::Blocked);
        let markdown = render_sprint_review_markdown(&review);
        assert!(markdown.contains("— Blocked"), "{markdown}");
        assert!(!markdown.contains("— Review"), "{markdown}");
    }
}
