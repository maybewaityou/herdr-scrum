//! The Retrospective: what the board recorded about a sprint, the human's notes
//! on it, and the action items they lead to.
//!
//! The planner backend can draft the notes. A draft only reaches the document
//! through the human's hands, and only the actions the human selected become
//! Product Backlog items (ADR 0001).

use std::fmt::Display;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail};
use jiff::{Timestamp, tz::TimeZone};
use serde::{Deserialize, Serialize};

use super::flow::{Impediment, StageTime, age, block_reason, duration, escalation_suffix};
use super::increment::{goal_outcome, points_suffix};
use super::planner::{extract_json, new_session_id, run_turn};
use super::sprint_events::{DocumentOutcome, file_stem, write_document};
use crate::config::{AgentLanguage, SprintPlannerConfig};
use crate::domain::{
    Board, EventKind, GoalProgress, Item, ItemKind, NewItem, Rework, ReworkBy, ScrumEvent, Sprint,
    SprintState, Status, Wording,
};
use crate::store::{ItemFilter, SprintFilter, Store};

/// Prefix of `external_ref` on retrospective action items.
pub const RETRO_REF_PREFIX: &str = "retro:";
/// Priority of an action item unless the human picks another.
pub const ACTION_PRIORITY: u8 = 2;

/// The headings of the human's notes. They are read again, so documents and the editor
/// always have them in English.
const WENT_WELL: &str = "What went well";
const TO_IMPROVE: &str = "What to improve";
const ACTION_ITEMS: &str = "Action items";
/// Starts the line that a document without action items ends with.
const RECORD_HINT: &str = "Record each action with `herdr-scrum retro add-action";

/// Longest reason or summary quoted from the board's history.
const MAX_QUOTE_CHARS: usize = 400;
const MAX_DRAFT_ENTRIES: usize = 10;
const MAX_ENTRY_CHARS: usize = 500;

// ---------------------------------------------------------------------------
// Action items
// ---------------------------------------------------------------------------

/// Every improvement item on the board, oldest first.
pub fn improvement_items(store: &Store, board_id: i64) -> anyhow::Result<Vec<Item>> {
    let mut items = board_items(store, board_id, false)?;
    items.retain(|item| item.kind == ItemKind::Improvement);
    items.sort_by_key(|item| item.id);
    Ok(items)
}

fn board_items(store: &Store, board_id: i64, include_archived: bool) -> anyhow::Result<Vec<Item>> {
    let filter = ItemFilter {
        status: None,
        sprint: SprintFilter::All,
        include_archived,
    };
    Ok(store.list_items(board_id, filter)?)
}

pub fn is_open(item: &Item) -> bool {
    !matches!(item.status, Status::Done | Status::Cancelled)
}

/// The sprint whose retrospective produced an action, from `retro:<sprint>`.
pub fn action_origin(item: &Item) -> Option<&str> {
    item.external_ref
        .as_deref()
        .and_then(|reference| reference.strip_prefix(RETRO_REF_PREFIX))
}

/// An action the human decided on.
#[derive(Debug, Clone)]
pub struct NewAction {
    pub text: String,
    pub acceptance: Option<String>,
    pub priority: u8,
    pub points: Option<u32>,
}

fn action_new_item(sprint: &Sprint, action: NewAction) -> anyhow::Result<NewItem> {
    let text = action.text.trim();
    if text.is_empty() {
        bail!("the action text must not be empty");
    }
    Ok(NewItem {
        kind: ItemKind::Improvement,
        title: text.to_string(),
        description: Some(format!(
            "Action item from the retrospective of {}.",
            sprint.name
        )),
        acceptance: action.acceptance,
        priority: action.priority,
        points: action.points,
        difficulty: None,
        labels: Vec::new(),
        external_ref: Some(format!("{RETRO_REF_PREFIX}{}", sprint.name)),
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

/// Put an action item into the Product Backlog.
pub fn add_action(
    store: &mut Store,
    board: &Board,
    sprint: &Sprint,
    action: NewAction,
) -> anyhow::Result<Item> {
    let new = action_new_item(sprint, action)?;
    Ok(store.create_item(board.id, &new, None)?)
}

// ---------------------------------------------------------------------------
// What the board recorded
// ---------------------------------------------------------------------------

/// One return from Review.
#[derive(Debug, Clone)]
pub struct RetroRework {
    pub key: String,
    pub title: String,
    pub rework: Rework,
}

/// What the board knows about a sprint, for its Retrospective.
#[derive(Debug, Clone)]
pub struct Retro {
    pub sprint: Sprint,
    /// The items that are still in the sprint. After it closed these are the
    /// finished and the archived ones.
    pub items: Vec<Item>,
    /// Unfinished items that went back to the Product Backlog when the sprint
    /// ended, and the status each had until then.
    pub carryover: Vec<(Item, Status)>,
    pub remaining_points: Option<u32>,
    /// Oldest first.
    pub reworks: Vec<RetroRework>,
    pub impediments: Vec<Impediment>,
    pub stages: Vec<StageTime>,
    /// Key and summary of each item's last Completion Report.
    reports: Vec<(String, String)>,
    /// Every improvement on the board; see [`action_origin`].
    actions: Vec<Item>,
}

impl Retro {
    /// The action items this Retrospective put into the Product Backlog.
    pub fn own_actions(&self) -> impl Iterator<Item = &Item> {
        self.actions
            .iter()
            .filter(|action| action_origin(action) == Some(self.sprint.name.as_str()))
    }

    /// Actions of earlier Retrospectives that nobody has finished.
    fn earlier_actions(&self) -> Vec<&Item> {
        self.actions
            .iter()
            .filter(|action| {
                is_open(action) && action_origin(action) != Some(self.sprint.name.as_str())
            })
            .collect()
    }
}

/// From when until when the sprint was active.
///
/// Its first day may also have seen the end of the sprint before it, which had
/// the same items if they were carried over.
fn active_between(
    sprint: &Sprint,
    sprints: &[Sprint],
    now: Timestamp,
    tz: &TimeZone,
) -> Option<(Timestamp, Timestamp)> {
    let closed_at = |sprint: &Sprint| sprint.closed_at.as_deref()?.parse::<Timestamp>().ok();
    let (first_day, _) = sprint.utc_bounds(tz)?;
    let until = closed_at(sprint).unwrap_or(now);
    let previous = sprints
        .iter()
        .filter(|other| other.id != sprint.id)
        .filter_map(closed_at)
        .filter(|at| *at < until)
        .max();
    let from = first_day.parse::<Timestamp>().ok()?;
    Some((previous.map_or(from, |at| at.max(from)), until))
}

/// Collect what the board recorded about `sprint`.
pub fn build_retro(store: &Store, board: &Board, sprint: &Sprint) -> anyhow::Result<Retro> {
    // Another write may have changed it, such as a recorded Sprint Review.
    let sprint = store
        .sprint_by_id(sprint.id)?
        .ok_or_else(|| anyhow!("sprint not found: {}", sprint.name))?;
    // Archived items count too, as they do in the velocity.
    let items = store.list_items_for_sprint(board.id, sprint.id, true)?;
    let events = store.events_for_board(board.id)?;
    let now = Timestamp::now();
    let (from, until) = active_between(
        &sprint,
        &store.list_sprints(board.id)?,
        now,
        &TimeZone::system(),
    )
    .ok_or_else(|| anyhow!("{} has invalid dates", sprint.name))?;

    // An item leaves the sprint when that ends without it, so only its history
    // tells. That is the work a Retrospective is most about.
    let carryover: Vec<(Item, Status)> = board_items(store, board.id, true)?
        .into_iter()
        .filter(|item| item.sprint_id != Some(sprint.id))
        .filter_map(|item| {
            let ended = events.get(&item.id)?.iter().find(|event| {
                (event.is(EventKind::SprintClosed) || event.is(EventKind::SprintCancelled))
                    && event.note.as_deref() == Some(sprint.name.as_str())
            })?;
            let status = ended.from_status?;
            Some((item, status))
        })
        .collect();
    let worked_on = || items.iter().chain(carryover.iter().map(|(item, _)| item));

    let within = |at: &str| {
        at.parse::<Timestamp>()
            .is_ok_and(|at| from <= at && at <= until)
    };
    let mut reworks = Vec::new();
    let mut reports = Vec::new();
    for item in worked_on() {
        let history = events.get(&item.id).map_or(&[][..], Vec::as_slice);
        let during = || history.iter().filter(|event| within(&event.at));
        reworks.extend(
            during()
                .filter_map(Rework::from_event)
                .map(|rework| RetroRework {
                    key: item.key.clone(),
                    title: item.title.clone(),
                    rework,
                }),
        );
        let report = during().rfind(|event| event.is(EventKind::CompletionReported));
        if let Some(summary) = report.and_then(|event| event.note.as_deref()) {
            reports.push((item.key.clone(), quote(summary)));
        }
    }
    reworks.sort_by(|a, b| a.rework.at.cmp(&b.rework.at));

    let stamp = |at: Timestamp| at.strftime("%Y-%m-%dT%H:%M:%SZ").to_string();
    let impediments = super::flow::impediments(
        &worked_on().cloned().collect::<Vec<_>>(),
        &events,
        now,
        Some(&stamp(from)),
        Some(&stamp(until)),
    );
    let stages = super::flow::stage_times(worked_on(), &events, from, until);
    let snapshots = store.list_snapshots(sprint.id)?;
    let actions = improvement_items(store, board.id)?;
    Ok(Retro {
        remaining_points: snapshots.last().map(|snapshot| snapshot.remaining_points),
        sprint,
        items,
        carryover,
        reworks,
        impediments,
        stages,
        reports,
        actions,
    })
}

/// Text from the history as part of one line.
fn quote(text: &str) -> String {
    shorten(text, MAX_QUOTE_CHARS)
}

fn shorten(text: &str, limit: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= limit {
        return line;
    }
    line.chars().take(limit).collect::<String>() + "…"
}

// ---------------------------------------------------------------------------
// The human's notes
// ---------------------------------------------------------------------------

/// An action that is not in the Product Backlog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProposedAction {
    pub text: String,
    /// The human wants it there.
    pub selected: bool,
}

/// What the human concludes from the sprint. The two texts are Markdown.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct RetroNotes {
    pub went_well: String,
    pub to_improve: String,
    pub actions: Vec<ProposedAction>,
}

/// Which part of the notes a line belongs to.
#[derive(Clone, Copy)]
enum Section {
    Before,
    WentWell,
    ToImprove,
    Actions,
}

impl Section {
    fn of_heading(line: &str) -> Option<Self> {
        let line = line.trim().strip_prefix("## ")?;
        [
            (WENT_WELL, Self::WentWell),
            (TO_IMPROVE, Self::ToImprove),
            (ACTION_ITEMS, Self::Actions),
        ]
        .into_iter()
        .find(|(heading, _)| line.eq_ignore_ascii_case(heading))
        .map(|(_, section)| section)
    }
}

impl RetroNotes {
    /// The notes as Markdown to edit. `hint` goes into a comment on top, which
    /// [`RetroNotes::parse`] leaves out again.
    pub fn to_markdown(&self, hint: &str) -> String {
        format!("<!--\n{hint}\n-->\n\n{}", self.sections())
    }

    /// The same without a comment.
    pub fn sections(&self) -> String {
        let mut out = self.reflection(Wording::ENGLISH);
        out.push_str(&format!("\n## {ACTION_ITEMS}\n\n"));
        for action in &self.actions {
            let mark = if action.selected { "x" } else { " " };
            out.push_str(&format!("- [{mark}] {}\n", action.text));
        }
        if self.actions.is_empty() {
            out.push_str("- [ ]\n");
        }
        out
    }

    /// The first two sections.
    pub fn reflection(&self, words: Wording) -> String {
        let section = |heading, text: &str| {
            let text = if text.is_empty() { "-" } else { text };
            format!("## {}\n\n{text}\n", words.say(heading, &[]))
        };
        let went_well = section(WENT_WELL, &self.went_well);
        went_well + "\n" + &section(TO_IMPROVE, &self.to_improve)
    }

    /// Read edited notes, or those in a Retrospective document. Text outside of
    /// the sections is kept with the nearest one, so that nothing gets lost;
    /// only the data that a document starts with is left out.
    pub fn parse(text: &str) -> Self {
        let text = text.trim_start();
        let text = text
            .strip_prefix("<!--")
            .and_then(|rest| rest.split_once("-->"))
            .map_or(text, |(_, rest)| rest);

        let mut before = String::new();
        let mut went_well = String::new();
        let mut to_improve = String::new();
        let mut actions: Vec<ProposedAction> = Vec::new();
        let mut section = Section::Before;
        for line in text.lines() {
            if let Some(next) = Section::of_heading(line) {
                section = next;
                continue;
            }
            let body = match section {
                Section::Before => &mut before,
                Section::WentWell => &mut went_well,
                Section::ToImprove => &mut to_improve,
                Section::Actions => {
                    read_action_line(&mut actions, line);
                    continue;
                }
            };
            body.push_str(line);
            body.push('\n');
        }
        if !before.trim_start().starts_with("# Retrospective") {
            went_well.insert_str(0, &before);
        }
        let clean = |text: String| match text.trim() {
            "-" => String::new(),
            text => text.to_string(),
        };
        Self {
            went_well: clean(went_well),
            to_improve: clean(to_improve),
            actions,
        }
    }

    /// Add what the planner proposes below what is there already. None of its
    /// actions is selected.
    pub fn add_draft(&mut self, draft: &RetroDraft) {
        let add = |body: &mut String, entries: &[String]| {
            for entry in entries.iter().map(|entry| format!("- {entry}")) {
                if body.lines().any(|line| line.trim() == entry) {
                    continue;
                }
                if !body.is_empty() {
                    body.push('\n');
                }
                body.push_str(&entry);
            }
        };
        add(&mut self.went_well, &draft.went_well);
        add(&mut self.to_improve, &draft.to_improve);
        for text in &draft.actions {
            if !self.actions.iter().any(|action| &action.text == text) {
                self.actions.push(ProposedAction {
                    text: text.clone(),
                    selected: false,
                });
            }
        }
    }

    /// Forget the selected actions once they are in the Product Backlog.
    pub fn drop_selected(&mut self) {
        self.actions.retain(|action| !action.selected);
    }
}

/// An action per list entry. An indented line continues the one above it.
fn read_action_line(actions: &mut Vec<ProposedAction>, line: &str) {
    let text = line.trim();
    if text.is_empty() || text.starts_with(RECORD_HINT) {
        return;
    }
    let entry = ["-", "*", "+"].into_iter().find_map(|bullet| {
        let rest = text.strip_prefix(bullet)?;
        (rest.is_empty() || rest.starts_with(' ')).then(|| rest.trim())
    });
    if entry.is_none()
        && line.starts_with([' ', '\t'])
        && let Some(last) = actions.last_mut()
    {
        last.text.push(' ');
        last.text.push_str(text);
        return;
    }
    let entry = entry.unwrap_or(text);
    let (selected, entry) = match entry.get(..3) {
        Some("[x]" | "[X]") => (true, &entry[3..]),
        Some("[ ]") => (false, &entry[3..]),
        _ => (false, entry),
    };
    let entry = entry.trim();
    if !entry.is_empty() {
        actions.push(ProposedAction {
            text: entry.to_string(),
            selected,
        });
    }
}

/// The notes in the document that an earlier session wrote for this sprint.
pub fn notes_in_document(board: &Board, retro: &Retro) -> Option<RetroNotes> {
    let text = std::fs::read_to_string(retro_doc_path(board, &retro.sprint)?).ok()?;
    // Names that differ only in special characters share a file name.
    if text.lines().next()?.trim() != title(&retro.sprint) {
        return None;
    }
    let mut notes = RetroNotes::parse(&text);
    notes.actions.retain(|action| {
        let first_word = action.text.split_whitespace().next();
        !retro
            .own_actions()
            .any(|own| Some(own.key.as_str()) == first_word)
    });
    for action in &mut notes.actions {
        // In a document a mark means done, not selected.
        action.selected = false;
    }
    Some(notes)
}

// ---------------------------------------------------------------------------
// The planner's draft
// ---------------------------------------------------------------------------

const DRAFT_REQUEST: &str =
    "Draft the retrospective now. Reply with ONLY the JSON object described in the instructions.";

/// What the planner proposes to note. Each entry is one line.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RetroDraft {
    #[serde(default)]
    pub went_well: Vec<String>,
    #[serde(default)]
    pub to_improve: Vec<String>,
    #[serde(default)]
    pub actions: Vec<String>,
}

/// The planner's instructions, with everything the board recorded.
pub fn draft_system_prompt(
    board: &Board,
    retro: &Retro,
    notes: &RetroNotes,
    language: &AgentLanguage,
) -> String {
    let mut prompt = format!(
        "You draft the notes of a Sprint Retrospective for herdr-scrum, a Scrum board for \
         coding-agent work: one human and a team of coding agents.\n\
         Board: {}\n\n\
         ## Record of the sprint\n\n{}",
        board.name,
        render_data(retro, Wording::ENGLISH)
    );
    if !retro.reports.is_empty() {
        prompt.push_str("\n## Completion Reports of the agents\n\n");
        for (key, summary) in &retro.reports {
            prompt.push_str(&format!("- {key}: {summary}\n"));
        }
    }
    let own: Vec<&Item> = retro.own_actions().collect();
    if *notes != RetroNotes::default() || !own.is_empty() {
        prompt.push_str("\n## Noted already; do not repeat it\n\n");
        for text in [&notes.went_well, &notes.to_improve] {
            if !text.is_empty() {
                prompt.push_str(&format!("{text}\n"));
            }
        }
        let proposed = notes.actions.iter().map(|action| action.text.as_str());
        for action in proposed.chain(own.iter().map(|action| action.title.as_str())) {
            prompt.push_str(&format!("- Action: {action}\n"));
        }
    }
    let language = match language {
        // Also the default, so it says nothing about the board.
        AgentLanguage::English => "the language of the Sprint Goal and the item titles".to_string(),
        AgentLanguage::Chinese => "Simplified Chinese".to_string(),
        AgentLanguage::Other(name) => name.clone(),
    };
    prompt.push_str(&format!(
        r#"
## Task
Propose what went well, what to improve and which actions to take. The human edits your draft and
decides which actions to take; you are read-only and change nothing.
- Use only what the record says and name the items (for example S-3). Do not guess at causes.
- Look for patterns: items returned from Review and why, what blocked work and for how long, stages
  where work waited, unfinished items, actions of earlier retrospectives that are still open.
- At most 5 entries per list, one or two sentences each. A list may be empty.
- An action is one concrete change to how the team works that can be checked in the next sprint.
- Write in {language}.

Reply with ONLY this JSON object. No markdown fences, no prose:
{{
  "went_well": ["..."],
  "to_improve": ["..."],
  "actions": ["..."]
}}"#
    ));
    prompt
}

/// Parse and validate the planner's reply.
pub fn parse_draft(text: &str) -> anyhow::Result<RetroDraft> {
    let json = extract_json(text).ok_or_else(|| anyhow!("reply did not contain a JSON object"))?;
    let raw: RetroDraft = serde_json::from_str(json)
        .map_err(|error| anyhow!("invalid retrospective JSON: {error}"))?;
    let clean = |entries: Vec<String>| -> Vec<String> {
        entries
            .iter()
            // One line, or an entry could start a section of the document.
            .map(|entry| shorten(entry, MAX_ENTRY_CHARS))
            .map(|entry| entry.trim_start_matches("- ").to_string())
            .filter(|entry| !entry.is_empty())
            .take(MAX_DRAFT_ENTRIES)
            .collect()
    };
    let draft = RetroDraft {
        went_well: clean(raw.went_well),
        to_improve: clean(raw.to_improve),
        actions: clean(raw.actions),
    };
    if draft == RetroDraft::default() {
        bail!("the planner proposed nothing");
    }
    Ok(draft)
}

/// Ask the configured planner backend for a draft. This can take minutes.
pub fn request_draft(
    planner: &SprintPlannerConfig,
    system: &str,
    cwd: &Path,
) -> anyhow::Result<RetroDraft> {
    let reply = run_turn(planner, &new_session_id(), system, cwd, DRAFT_REQUEST)?;
    parse_draft(&reply)
}

// ---------------------------------------------------------------------------
// The document
// ---------------------------------------------------------------------------

/// Default location of the Retrospective document.
pub fn retro_doc_path(board: &Board, sprint: &Sprint) -> Option<PathBuf> {
    let root = PathBuf::from(board.repo_root.as_deref()?);
    root.is_dir().then(|| {
        root.join("docs/retro")
            .join(format!("{}.md", file_stem(&sprint.name, &['-', '_'])))
    })
}

#[derive(Debug, Clone)]
pub struct RetroWritten {
    pub outcome: DocumentOutcome,
    /// The selected actions, which are in the Product Backlog now.
    pub created: Vec<Item>,
}

/// Write the document and put the selected actions into the Product Backlog.
/// Nothing at all happens if there is a document already, unless `overwrite`.
pub fn write_retro(
    store: &mut Store,
    board: &Board,
    sprint: &Sprint,
    notes: &RetroNotes,
    path: &Path,
    overwrite: bool,
) -> anyhow::Result<RetroWritten> {
    // Actions that are in the backlog already, from an earlier write or another
    // session, are not added twice.
    let mut known: Vec<String> = build_retro(store, board, sprint)?
        .own_actions()
        .map(|action| action.title.trim().to_string())
        .collect();
    let mut items = Vec::new();
    for action in notes.actions.iter().filter(|action| action.selected) {
        let new = action_new_item(
            sprint,
            NewAction {
                text: action.text.clone(),
                acceptance: None,
                priority: ACTION_PRIORITY,
                points: None,
            },
        )?;
        if known.contains(&new.title) {
            continue;
        }
        known.push(new.title.clone());
        items.push(new);
    }
    let written = write_document(
        store,
        sprint,
        ScrumEvent::Retrospective,
        path,
        overwrite,
        items,
        |store| {
            let retro = build_retro(store, board, sprint)?;
            Ok(render_retro_markdown(&retro, notes))
        },
    )?;
    Ok(RetroWritten {
        outcome: written.outcome,
        created: written.created,
    })
}

fn title(sprint: &Sprint) -> String {
    format!("# Retrospective · {}", sprint.name)
}

/// The data that the Retrospective starts from: everything before the notes.
pub fn render_data(retro: &Retro, words: Wording) -> String {
    let sprint = &retro.sprint;
    let done: Vec<&Item> = retro
        .items
        .iter()
        .filter(|item| item.status == Status::Done)
        .collect();
    let done_points: u32 = done.iter().filter_map(|item| item.points).sum();

    let mut out = format!("{}\n\n", title(sprint));
    let mut fact = |template, values: &[&dyn Display]| {
        out.push_str(&format!("- {}\n", words.say(template, values)));
    };
    fact("Dates: {} → {}", &[&sprint.starts_on, &sprint.ends_on]);
    fact("State: {}", &[&words.say(sprint.state.as_str(), &[])]);
    if let Some(goal) = &sprint.goal {
        fact("Goal: {}", &[goal]);
    }
    let GoalProgress { done: met, total } = sprint
        .goal_progress
        .unwrap_or_else(|| GoalProgress::of(&retro.items));
    if total > 0 {
        fact("Goal items done: {}/{}", &[&met, &total]);
    }
    match sprint.goal_met {
        Some(outcome) => {
            let outcome = goal_outcome(outcome, sprint.goal_note.as_deref(), words);
            fact("Goal outcome: {}", &[&outcome]);
        }
        None if sprint.goal.is_some() && sprint.state == SprintState::Closed => {
            fact("Goal outcome: {}", &[&words.say("not recorded", &[])]);
        }
        None => {}
    }
    if let Some(capacity) = sprint.capacity_points {
        fact("Capacity: {} points", &[&capacity]);
    }
    match sprint.committed_points {
        Some(points) => fact("Committed: {} points", &[&points]),
        None => fact("Committed: -", &[]),
    }
    // A cancelled sprint records no velocity, as in `report velocity`.
    if sprint.state != SprintState::Cancelled {
        let velocity = sprint.velocity_points.unwrap_or(done_points);
        fact("Velocity: {} points ({})", &[&velocity, &done.len()]);
    }
    if let Some(remaining) = retro.remaining_points {
        fact("Remaining at close: {} points", &[&remaining]);
    }
    fact("Completed items:", &[]);
    if done.is_empty() {
        out.push_str(&format!("  - {}\n", words.say("(none)", &[])));
    } else {
        for item in done {
            out.push_str(&format!("  - {}\n", item_line(item, words)));
        }
    }
    if !retro.carryover.is_empty() {
        let returned = words.say(
            "Returned to the Product Backlog when the sprint ended:",
            &[],
        );
        out.push_str(&format!("- {returned}\n"));
        for (item, status) in &retro.carryover {
            let status = words.say(status.label(), &[]);
            out.push_str(&format!(
                "  - {}\n",
                words.say("{} — was {}", &[&item_line(item, words), &status])
            ));
        }
    }

    out.push_str(&render_reworks(&retro.reworks, words));
    out.push_str(&render_impediments(&retro.impediments, words));
    let time = words.say("Time in each stage", &[]);
    out.push_str(&format!("\n## {time}\n\n"));
    for stage in &retro.stages {
        let spent = match &stage.longest {
            Some((key, longest)) => words.say(
                "{} across {} item(s), longest {} ({})",
                &[
                    &duration(stage.minutes, words),
                    &stage.items,
                    key,
                    &duration(*longest, words),
                ],
            ),
            None => "-".to_string(),
        };
        let status = words.say(stage.status.label(), &[]);
        out.push_str(&format!("- {}\n", words.say("{}: {}", &[&status, &spent])));
    }

    // Close the loop: earlier actions still open are reviewed first.
    let earlier = retro.earlier_actions();
    if !earlier.is_empty() {
        let open = words.say("Open action items from earlier retrospectives", &[]);
        out.push_str(&format!("\n## {open}\n\n"));
        for action in earlier {
            let origin = action_origin(action).map(|origin| words.say(" (from {})", &[&origin]));
            out.push_str(&format!(
                "{}{}\n",
                action_line(action, words),
                origin.unwrap_or_default()
            ));
        }
    }
    out
}

fn item_line(item: &Item, words: Wording) -> String {
    let points = points_suffix(item.points, words);
    format!("{} {}{points}", item.key, item.title)
}

/// An action item that the board tracks.
pub fn action_line(action: &Item, words: Wording) -> String {
    // As on the board: an item in Review is in Blocked while one of its agents waits.
    let status = action.column();
    let mark = if status == Status::Done { "x" } else { " " };
    format!(
        "- [{mark}] {} {} — {}",
        action.key,
        action.title,
        words.say(status.label(), &[])
    )
}

fn render_reworks(reworks: &[RetroRework], words: Wording) -> String {
    let mut out = format!("\n## {}\n\n", words.say("Rework", &[]));
    if reworks.is_empty() {
        let none = words.say("Nothing was returned from Review.", &[]);
        out.push_str(&format!("{none}\n"));
        return out;
    }
    let count = words.say("{} return(s) from Review:", &[&reworks.len()]);
    out.push_str(&format!("{count}\n\n"));
    for entry in reworks {
        let by = match entry.rework.by {
            ReworkBy::Human => "human",
            ReworkBy::AutomaticReview => "Automatic Review",
        };
        out.push_str(&format!(
            "- {} {} — {}\n",
            entry.key,
            entry.title,
            words.say(
                "by {}: {}",
                &[&words.say(by, &[]), &quote(&entry.rework.reason)]
            )
        ));
    }
    out
}

fn render_impediments(impediments: &[Impediment], words: Wording) -> String {
    let mut out = format!("\n## {}\n\n", words.say("Impediments", &[]));
    if impediments.is_empty() {
        let none = words.say("Nothing was blocked.", &[]);
        out.push_str(&format!("{none}\n"));
        return out;
    }
    let total: i64 = impediments.iter().map(|item| item.hours).sum();
    let count = words.say(
        "{} blocked period(s), {} in total:",
        &[&impediments.len(), &age(total, words)],
    );
    out.push_str(&format!("{count}\n\n"));
    for impediment in impediments {
        let raised_by = words.say(impediment.raised_by, &[]);
        let mut block = words.say("{} by {}", &[&age(impediment.hours, words), &raised_by]);
        if let Some(reason) = &impediment.reason {
            let reason = quote(&block_reason(reason, words));
            block = words.say("{}: {}", &[&block, &reason]);
        }
        out.push_str(&format!(
            "- {} {} — {block}{}\n",
            impediment.key,
            impediment.title,
            escalation_suffix(impediment.escalations, words)
        ));
    }
    out
}

/// The whole document. Actions that are not in the Product Backlog have no key
/// and no checkbox, because nothing would ever check it.
pub fn render_retro_markdown(retro: &Retro, notes: &RetroNotes) -> String {
    let words = Wording::ENGLISH;
    let mut out = render_data(retro, words);
    out.push('\n');
    out.push_str(&notes.reflection(words));
    out.push_str(&format!("\n## {ACTION_ITEMS}\n\n"));

    let own: Vec<&Item> = retro.own_actions().collect();
    let proposed: Vec<&ProposedAction> = notes
        .actions
        .iter()
        .filter(|action| !own.iter().any(|own| own.title == action.text))
        .collect();
    for action in &own {
        out.push_str(&format!("{}\n", action_line(action, words)));
    }
    for action in &proposed {
        out.push_str(&format!("- {}\n", action.text));
    }
    if own.is_empty() && proposed.is_empty() {
        out.push_str(&format!(
            "- [ ]\n\n{RECORD_HINT} --sprint {} \"...\"` so it lands in the Product Backlog.\n",
            retro.sprint.name
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::AgentStatus;
    use crate::store::{AgentStateUpdate, NewRework};

    struct Fixture {
        dir: tempfile::TempDir,
        store: Store,
        board: Board,
        sprint: Sprint,
    }

    /// S-1 is Done after a Rework. S-2 was blocked when the sprint closed.
    fn closed_sprint() -> Fixture {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut store = Store::open_in_memory().expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", Some(dir.path()))
            .expect("board");
        let sprint = store
            .start_sprint(board.id, "s1", 7, Some("ship it"))
            .expect("sprint");
        for (title, points) in [("retry", 3), ("export", 5)] {
            let mut new = action("");
            new.title = title.to_string();
            new.points = Some(points);
            store
                .create_item(board.id, &new, Some(sprint.id))
                .expect("item");
        }
        let mut advance = |key: &str, statuses: &[Status]| {
            for status in statuses {
                store.move_item(board.id, key, *status).expect("move");
            }
        };
        advance("S-1", &[Status::Ready, Status::InProgress, Status::Review]);
        advance("S-2", &[Status::Ready, Status::InProgress]);
        let rework = NewRework {
            commit: None,
            unmerged_base: None,
            by: ReworkBy::Human,
            reason: "No test for\n\n## What went well\n- the timeout",
            kind: None,
            agent_kind: None,
        };
        store
            .rework_item(board.id, "S-1", rework, None)
            .expect("rework");
        for status in [Status::Review, Status::Done] {
            store.move_item(board.id, "S-1", status).expect("move");
        }
        store
            .block_item(board.id, "S-2", Some("no API key"), None)
            .expect("block");
        store.close_sprint(board.id).expect("close");
        let sprint = store.sprint_by_id(sprint.id).unwrap().unwrap();
        Fixture {
            dir,
            store,
            board,
            sprint,
        }
    }

    fn action(title: &str) -> NewItem {
        NewItem {
            kind: ItemKind::Task,
            title: title.to_string(),
            description: None,
            acceptance: None,
            priority: 3,
            points: None,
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

    fn proposed(text: &str, selected: bool) -> ProposedAction {
        ProposedAction {
            text: text.to_string(),
            selected,
        }
    }

    fn backlog_titles(fixture: &Fixture) -> Vec<String> {
        improvement_items(&fixture.store, fixture.board.id)
            .unwrap()
            .into_iter()
            .map(|item| item.title)
            .collect()
    }

    #[test]
    fn the_data_covers_rework_blocks_and_unfinished_items() {
        let fixture = closed_sprint();
        let retro = build_retro(&fixture.store, &fixture.board, &fixture.sprint).expect("retro");
        let data = render_data(&retro, Wording::ENGLISH);

        for line in [
            "# Retrospective · s1",
            "- Goal: ship it",
            "- Goal outcome: not recorded",
            "- Committed: 8 points",
            "- Velocity: 3 points (1)",
            "- Remaining at close: 5 points",
            "  - S-1 retry (3 pts)",
            "  - S-2 export (5 pts) — was Blocked",
            "- S-1 retry — by human: No test for ## What went well - the timeout",
            "- S-2 export — 0h by human: no API key",
        ] {
            assert!(data.lines().any(|found| found == line), "{line}\n{data}");
        }
        assert!(
            data.contains("\n## Time in each stage\n\n- Ready: "),
            "{data}"
        );
    }

    #[test]
    fn a_cancelled_sprint_has_no_velocity_in_the_retro() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut store = Store::open_in_memory().expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", Some(dir.path()))
            .expect("board");
        let sprint = store.start_sprint(board.id, "s1", 7, None).expect("sprint");
        let mut new = action("shipped");
        new.points = Some(3);
        store
            .create_item(board.id, &new, Some(sprint.id))
            .expect("item");
        for status in [
            Status::Ready,
            Status::InProgress,
            Status::Review,
            Status::Done,
        ] {
            store.move_item(board.id, "S-1", status).expect("move");
        }
        store.cancel_sprint(board.id, "pivot").expect("cancel");
        let sprint = store.sprint_by_id(sprint.id).unwrap().unwrap();
        assert_eq!(sprint.state, SprintState::Cancelled);

        let retro = build_retro(&store, &board, &sprint).expect("retro");
        let data = render_data(&retro, Wording::ENGLISH);
        assert!(
            !data.lines().any(|line| line.starts_with("- Velocity:")),
            "a cancelled sprint has no velocity:\n{data}"
        );
        assert!(
            data.lines().any(|line| line == "  - S-1 shipped (3 pts)"),
            "{data}"
        );
    }

    #[test]
    fn the_time_of_a_sprint_ends_with_it_and_starts_after_the_one_before() {
        let sprint = |id, starts_on: &str, closed_at: Option<&str>| -> Sprint {
            serde_json::from_value(serde_json::json!({
                "id": id, "board_id": 1, "name": format!("s{id}"), "goal": null,
                "starts_on": starts_on, "ends_on": "2026-12-14", "state": "closed",
                "velocity_points": null, "created_at": "2026-12-01T00:00:00Z",
                "closed_at": closed_at
            }))
            .expect("sprint")
        };
        let first = sprint(1, "2026-12-01", Some("2026-12-08T15:00:00Z"));
        let second = sprint(2, "2026-12-08", Some("2026-12-20T09:00:00Z"));
        let third = sprint(3, "2026-12-21", None);
        let sprints = [third.clone(), second.clone(), first.clone()];
        let now = "2026-12-22T00:00:00Z".parse().unwrap();
        let between = |sprint| {
            let (from, until) = active_between(sprint, &sprints, now, &TimeZone::UTC).unwrap();
            (from.to_string(), until.to_string())
        };
        let expected = |from: &str, until: &str| (from.to_string(), until.to_string());

        assert_eq!(
            between(&first),
            expected("2026-12-01T00:00:00Z", "2026-12-08T15:00:00Z")
        );
        assert_eq!(
            between(&second),
            expected("2026-12-08T15:00:00Z", "2026-12-20T09:00:00Z")
        );
        assert_eq!(
            between(&third),
            expected("2026-12-21T00:00:00Z", "2026-12-22T00:00:00Z")
        );
    }

    #[test]
    fn edited_notes_survive_the_round_trip() {
        let notes = RetroNotes {
            went_well: "- S-1 shipped\n  - with tests\n\nA paragraph.".to_string(),
            to_improve: String::new(),
            actions: vec![
                proposed("Smaller items", true),
                proposed("Ask early", false),
            ],
        };
        let text = notes.to_markdown("Mark an action with [x].");
        assert!(text.starts_with("<!--\nMark an action"), "{text}");
        assert_eq!(RetroNotes::parse(&text), notes);
        let empty = RetroNotes::default();
        assert_eq!(RetroNotes::parse(&empty.to_markdown("hint")), empty);
        assert_eq!(RetroNotes::parse(""), empty);
    }

    #[test]
    fn nothing_the_human_writes_gets_lost() {
        let notes = RetroNotes::parse(
            "Above all\n\n## what went well\n- a\n## Extra\nmore\n## Action items\n\
             * [X] First\n  goes on\n- second\nloose text\n- [ ]\n-\n",
        );
        assert_eq!(notes.went_well, "Above all\n\n- a\n## Extra\nmore");
        assert_eq!(
            notes.actions,
            [
                proposed("First goes on", true),
                proposed("second", false),
                proposed("loose text", false),
            ]
        );
    }

    #[test]
    fn a_draft_is_added_below_and_selects_nothing() {
        let draft = parse_draft(
            "Sure:\n{\"went_well\":[\"- S-1 shipped\",\" \"],\
             \"to_improve\":[\"Reviews\\n## Action items\\n- [x] sneak in\"],\
             \"actions\":[\"Ask early\",\"Smaller items\"]}",
        )
        .expect("draft");
        let mut notes = RetroNotes {
            went_well: "- mine\n- S-1 shipped".to_string(),
            to_improve: String::new(),
            actions: vec![proposed("Smaller items", true)],
        };
        notes.add_draft(&draft);
        assert_eq!(notes.went_well, "- mine\n- S-1 shipped");
        assert_eq!(notes.to_improve, "- Reviews ## Action items - [x] sneak in");
        assert_eq!(
            notes.actions,
            [
                proposed("Smaller items", true),
                proposed("Ask early", false)
            ]
        );
        assert_eq!(RetroNotes::parse(&notes.to_markdown("hint")), notes);

        assert!(parse_draft("no json").is_err());
        assert!(parse_draft("{\"went_well\":[]}").is_err());
        assert!(parse_draft("{\"went_well\":\"text\"}").is_err());
    }

    #[test]
    fn the_planner_gets_the_record_and_what_was_noted() {
        let mut fixture = closed_sprint();
        let new = NewAction {
            text: "Get keys first".to_string(),
            acceptance: None,
            priority: ACTION_PRIORITY,
            points: None,
        };
        add_action(&mut fixture.store, &fixture.board, &fixture.sprint, new).expect("action");
        let retro = build_retro(&fixture.store, &fixture.board, &fixture.sprint).expect("retro");
        let notes = RetroNotes {
            went_well: "- calm week".to_string(),
            ..RetroNotes::default()
        };
        let prompt = draft_system_prompt(&fixture.board, &retro, &notes, &AgentLanguage::Chinese);
        for text in [
            "no API key",
            "No test for",
            "- calm week\n- Action: Get keys first",
            "Write in Simplified Chinese.",
        ] {
            assert!(prompt.contains(text), "{text}\n{prompt}");
        }
        let prompt = draft_system_prompt(
            &fixture.board,
            &retro,
            &RetroNotes::default(),
            &AgentLanguage::English,
        );
        assert!(prompt.contains("Write in the language of the Sprint Goal"));
    }

    #[test]
    fn only_selected_actions_enter_the_backlog_and_only_once() {
        let mut fixture = closed_sprint();
        let path = retro_doc_path(&fixture.board, &fixture.sprint).expect("path");
        assert_eq!(path, fixture.dir.path().join("docs/retro/s1.md"));
        let mut notes = RetroNotes {
            went_well: "- S-1 shipped".to_string(),
            to_improve: "- keys".to_string(),
            actions: vec![proposed("Get keys first", true), proposed("Pair up", false)],
        };
        let mut write = |notes: &RetroNotes, overwrite| {
            let Fixture {
                store,
                board,
                sprint,
                ..
            } = &mut fixture;
            write_retro(store, board, sprint, notes, &path, overwrite).expect("write")
        };

        let written = write(&notes, false);
        assert_eq!(written.outcome, DocumentOutcome::Written);
        assert_eq!(written.created.len(), 1);
        let created = &written.created[0];
        assert_eq!(created.external_ref.as_deref(), Some("retro:s1"));
        assert_eq!((created.priority, created.sprint_id), (2, None));

        // It is kept, and nothing is added to the backlog either.
        notes.actions[1].selected = true;
        let kept = write(&notes, false);
        assert_eq!(kept.outcome, DocumentOutcome::Kept);
        assert!(kept.created.is_empty());

        notes.actions[1].selected = false;
        assert!(write(&notes, true).created.is_empty(), "known already");
        assert_eq!(backlog_titles(&fixture), ["Get keys first"]);

        let document = std::fs::read_to_string(&path).unwrap();
        assert!(
            document.ends_with(
                "\n## What went well\n\n- S-1 shipped\n\n## What to improve\n\n- keys\n\n\
                 ## Action items\n\n- [ ] S-3 Get keys first — Backlog\n- Pair up\n"
            ),
            "{document}"
        );
        // A later session goes on from there.
        let retro = build_retro(&fixture.store, &fixture.board, &fixture.sprint).expect("retro");
        assert!(retro.sprint.retro_held_at.is_some());
        notes.drop_selected();
        assert_eq!(notes_in_document(&fixture.board, &retro), Some(notes));
    }

    #[test]
    fn notes_come_only_from_the_document_of_the_sprint() {
        let fixture = closed_sprint();
        let retro = build_retro(&fixture.store, &fixture.board, &fixture.sprint).expect("retro");
        assert_eq!(notes_in_document(&fixture.board, &retro), None);

        let path = retro_doc_path(&fixture.board, &fixture.sprint).expect("path");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        // What `retro write` left behind, with a mark that the human set.
        let empty = render_retro_markdown(&retro, &RetroNotes::default());
        std::fs::write(&path, empty.replace("- [ ]\n", "- [x] Talked\n")).unwrap();
        assert_eq!(
            notes_in_document(&fixture.board, &retro),
            Some(RetroNotes {
                actions: vec![proposed("Talked", false)],
                ..RetroNotes::default()
            })
        );
        std::fs::write(&path, empty.replace("· s1", "· s/1")).unwrap();
        assert_eq!(notes_in_document(&fixture.board, &retro), None);
    }

    /// The status shown is the column of the board: Blocked while an agent waits in Review.
    #[test]
    fn the_status_of_an_action_item_follows_its_column() {
        let mut fixture = closed_sprint();
        let own = add_action(
            &mut fixture.store,
            &fixture.board,
            &fixture.sprint,
            NewAction {
                text: "Pair up".to_string(),
                acceptance: None,
                priority: ACTION_PRIORITY,
                points: None,
            },
        )
        .expect("own action");
        let mut earlier = action("Earlier improvement");
        earlier.kind = ItemKind::Improvement;
        earlier.external_ref = Some(format!("{RETRO_REF_PREFIX}s0"));
        let earlier = fixture
            .store
            .create_item(fixture.board.id, &earlier, None)
            .expect("earlier action");
        let board = &fixture.board;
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
        prepare(&mut fixture.store, &own, "w9:p1");
        prepare(&mut fixture.store, &earlier, "w9:p2");
        let live = ["w9:p1", "w9:p2"].map(|pane| AgentStateUpdate {
            pane_id: Some(pane.to_string()),
            agent_name: None,
            status: AgentStatus::Blocked,
        });
        fixture
            .store
            .apply_agent_states(board.id, &live)
            .expect("sync");
        for item in [&own, &earlier] {
            let waiting = fixture
                .store
                .get_item(board.id, &item.key)
                .unwrap()
                .unwrap();
            assert_eq!(
                (waiting.status, waiting.column()),
                (Status::Review, Status::Blocked)
            );
        }

        let retro = build_retro(&fixture.store, board, &fixture.sprint).expect("retro");
        let document = render_retro_markdown(&retro, &RetroNotes::default());
        let own_line = format!("- [ ] {} {} — Blocked", own.key, own.title);
        assert!(document.contains(&own_line), "{document}");
        assert!(
            !document.contains(&format!("{} {} — Review", own.key, own.title)),
            "{document}"
        );
        let earlier_line = format!(
            "- [ ] {} {} — Blocked (from s0)",
            earlier.key, earlier.title
        );
        let data = render_data(&retro, Wording::ENGLISH);
        assert!(data.contains(&earlier_line), "{data}");
        assert!(
            !data.contains(&format!("{} {} — Review", earlier.key, earlier.title)),
            "{data}"
        );
    }
}
