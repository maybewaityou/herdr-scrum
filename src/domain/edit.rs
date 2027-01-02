//! Edits of an item: what one sets, which fields it has changed, and what the description and the
//! acceptance criteria said before.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize};

use super::{Difficulty, DomainError, EventKind, Item, ItemEvent, ItemKind, Status};

/// A field of an item that an edit can change, in the order in which the history names them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EditedField {
    Title,
    Kind,
    Priority,
    Points,
    Difficulty,
    Labels,
    ExternalRef,
    DueOn,
    EstimateMinutes,
    SpentMinutes,
    Machine,
    BaseBranch,
    Description,
    Acceptance,
}

impl EditedField {
    pub const ALL: [EditedField; 14] = [
        EditedField::Title,
        EditedField::Kind,
        EditedField::Priority,
        EditedField::Points,
        EditedField::Difficulty,
        EditedField::Labels,
        EditedField::ExternalRef,
        EditedField::DueOn,
        EditedField::EstimateMinutes,
        EditedField::SpentMinutes,
        EditedField::Machine,
        EditedField::BaseBranch,
        EditedField::Description,
        EditedField::Acceptance,
    ];

    /// As the history and `--json` name it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::Kind => "kind",
            Self::Priority => "priority",
            Self::Points => "points",
            Self::Difficulty => "difficulty",
            Self::Labels => "labels",
            Self::ExternalRef => "external_ref",
            Self::DueOn => "due_on",
            Self::EstimateMinutes => "estimate_minutes",
            Self::SpentMinutes => "spent_minutes",
            Self::Machine => "machine",
            Self::BaseBranch => "base_branch",
            Self::Description => "description",
            Self::Acceptance => "acceptance",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|field| field.as_str() == name)
    }

    /// The fields in which an item differs `after` an edit.
    pub fn changed(before: &Item, after: &Item) -> Vec<Self> {
        let differs = |field: &Self| match field {
            Self::Title => before.title != after.title,
            Self::Kind => before.kind != after.kind,
            Self::Priority => before.priority != after.priority,
            Self::Points => before.points != after.points,
            Self::Difficulty => before.difficulty != after.difficulty,
            Self::Labels => before.labels != after.labels,
            Self::ExternalRef => before.external_ref != after.external_ref,
            Self::DueOn => before.due_on != after.due_on,
            Self::EstimateMinutes => before.estimate_minutes != after.estimate_minutes,
            Self::SpentMinutes => before.spent_minutes != after.spent_minutes,
            Self::Machine => before.machine != after.machine,
            Self::BaseBranch => before.base_branch != after.base_branch,
            Self::Description => !says_the_same(&before.description, &after.description),
            Self::Acceptance => !says_the_same(&before.acceptance, &after.acceptance),
        };
        Self::ALL.into_iter().filter(differs).collect()
    }
}

/// An edit cuts off the blanks around a text, which changes nothing for whoever reads it.
fn says_the_same(one: &Option<String>, other: &Option<String>) -> bool {
    let text = |text: &Option<String>| text.as_deref().unwrap_or_default().trim().to_string();
    text(one) == text(other)
}

/// What an edit sets. `None` keeps the value that the item has when the edit is written, which may
/// be another one than the editor has seen; `Some(None)` clears it.
///
/// As JSON it has only the fields that it sets, as the protocol of the Hub writes them, and reading
/// it refuses any other. The Base Branch and the parent are not among them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ItemEdit {
    #[serde(deserialize_with = "set", skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(deserialize_with = "set", skip_serializing_if = "Option::is_none")]
    pub kind: Option<ItemKind>,
    #[serde(deserialize_with = "set", skip_serializing_if = "Option::is_none")]
    pub priority: Option<u8>,
    #[serde(deserialize_with = "set", skip_serializing_if = "Option::is_none")]
    pub points: Option<Option<u32>>,
    #[serde(deserialize_with = "set", skip_serializing_if = "Option::is_none")]
    pub difficulty: Option<Option<Difficulty>>,
    #[serde(deserialize_with = "set", skip_serializing_if = "Option::is_none")]
    pub description: Option<Option<String>>,
    #[serde(deserialize_with = "set", skip_serializing_if = "Option::is_none")]
    pub acceptance: Option<Option<String>>,
    #[serde(deserialize_with = "set", skip_serializing_if = "Option::is_none")]
    pub labels: Option<Vec<String>>,
    #[serde(deserialize_with = "set", skip_serializing_if = "Option::is_none")]
    pub external_ref: Option<Option<String>>,
    #[serde(deserialize_with = "set", skip_serializing_if = "Option::is_none")]
    pub due_on: Option<Option<String>>,
    #[serde(deserialize_with = "set", skip_serializing_if = "Option::is_none")]
    pub estimate_minutes: Option<Option<u32>>,
    #[serde(deserialize_with = "set", skip_serializing_if = "Option::is_none")]
    pub spent_minutes: Option<Option<u32>>,
    #[serde(deserialize_with = "set", skip_serializing_if = "Option::is_none")]
    pub machine: Option<Option<String>>,
    #[serde(skip)]
    pub base_branch: Option<Option<String>>,
    #[serde(skip)]
    pub parent: Option<Option<String>>,
}

impl ItemEdit {
    /// Sets every field to what `item` has.
    pub fn of(item: &Item) -> Self {
        Self {
            title: Some(item.title.clone()),
            kind: Some(item.kind),
            priority: Some(item.priority),
            points: Some(item.points),
            difficulty: Some(item.difficulty),
            description: Some(item.description.clone()),
            acceptance: Some(item.acceptance.clone()),
            labels: Some(item.labels.clone()),
            external_ref: Some(item.external_ref.clone()),
            due_on: Some(item.due_on.clone()),
            estimate_minutes: Some(item.estimate_minutes),
            spent_minutes: Some(item.spent_minutes),
            machine: Some(item.machine.clone()),
            base_branch: Some(item.base_branch.clone()),
            parent: None,
        }
    }

    /// Leaves out what `other` sets to the same.
    pub fn without(self, other: &Self) -> Self {
        fn new<T: PartialEq>(mine: Option<T>, other: &Option<T>) -> Option<T> {
            mine.filter(|mine| other.as_ref() != Some(mine))
        }
        Self {
            title: new(self.title, &other.title),
            kind: new(self.kind, &other.kind),
            priority: new(self.priority, &other.priority),
            points: new(self.points, &other.points),
            difficulty: new(self.difficulty, &other.difficulty),
            description: new(self.description, &other.description),
            acceptance: new(self.acceptance, &other.acceptance),
            labels: new(self.labels, &other.labels),
            external_ref: new(self.external_ref, &other.external_ref),
            due_on: new(self.due_on, &other.due_on),
            estimate_minutes: new(self.estimate_minutes, &other.estimate_minutes),
            spent_minutes: new(self.spent_minutes, &other.spent_minutes),
            machine: new(self.machine, &other.machine),
            base_branch: new(self.base_branch, &other.base_branch),
            parent: new(self.parent, &other.parent),
        }
    }

    /// Keeps only the fields that `other` sets as well, to whatever.
    pub fn only(self, other: &Self) -> Self {
        self.where_other(other, true)
    }

    /// Keeps only the fields that `other` does not set.
    pub fn except(self, other: &Self) -> Self {
        self.where_other(other, false)
    }

    /// Do not set `field`.
    pub fn leave_out(&mut self, field: EditedField) {
        match field {
            EditedField::Title => self.title = None,
            EditedField::Kind => self.kind = None,
            EditedField::Priority => self.priority = None,
            EditedField::Points => self.points = None,
            EditedField::Difficulty => self.difficulty = None,
            EditedField::Labels => self.labels = None,
            EditedField::ExternalRef => self.external_ref = None,
            EditedField::DueOn => self.due_on = None,
            EditedField::EstimateMinutes => self.estimate_minutes = None,
            EditedField::SpentMinutes => self.spent_minutes = None,
            EditedField::Machine => self.machine = None,
            EditedField::BaseBranch => self.base_branch = None,
            EditedField::Description => self.description = None,
            EditedField::Acceptance => self.acceptance = None,
        }
    }

    fn where_other(self, other: &Self, sets: bool) -> Self {
        let kept = |is_set: bool| is_set == sets;
        Self {
            title: self.title.filter(|_| kept(other.title.is_some())),
            kind: self.kind.filter(|_| kept(other.kind.is_some())),
            priority: self.priority.filter(|_| kept(other.priority.is_some())),
            points: self.points.filter(|_| kept(other.points.is_some())),
            difficulty: self.difficulty.filter(|_| kept(other.difficulty.is_some())),
            description: self
                .description
                .filter(|_| kept(other.description.is_some())),
            acceptance: self.acceptance.filter(|_| kept(other.acceptance.is_some())),
            labels: self.labels.filter(|_| kept(other.labels.is_some())),
            external_ref: self
                .external_ref
                .filter(|_| kept(other.external_ref.is_some())),
            due_on: self.due_on.filter(|_| kept(other.due_on.is_some())),
            estimate_minutes: self
                .estimate_minutes
                .filter(|_| kept(other.estimate_minutes.is_some())),
            spent_minutes: self
                .spent_minutes
                .filter(|_| kept(other.spent_minutes.is_some())),
            machine: self.machine.filter(|_| kept(other.machine.is_some())),
            base_branch: self
                .base_branch
                .filter(|_| kept(other.base_branch.is_some())),
            parent: self.parent.filter(|_| kept(other.parent.is_some())),
        }
    }

    /// The `item` with what this sets. The parent is not part of an item that is shown.
    pub fn onto(self, item: Item) -> Item {
        Item {
            title: self.title.unwrap_or(item.title),
            kind: self.kind.unwrap_or(item.kind),
            priority: self.priority.unwrap_or(item.priority),
            points: self.points.unwrap_or(item.points),
            difficulty: self.difficulty.unwrap_or(item.difficulty),
            description: self.description.unwrap_or(item.description),
            acceptance: self.acceptance.unwrap_or(item.acceptance),
            labels: self.labels.unwrap_or(item.labels),
            external_ref: self.external_ref.unwrap_or(item.external_ref),
            due_on: self.due_on.unwrap_or(item.due_on),
            estimate_minutes: self.estimate_minutes.unwrap_or(item.estimate_minutes),
            spent_minutes: self.spent_minutes.unwrap_or(item.spent_minutes),
            machine: self.machine.unwrap_or(item.machine),
            base_branch: self.base_branch.unwrap_or(item.base_branch),
            ..item
        }
    }

    /// What it sets `field` to, as the human's editor shows it; empty if that is nothing. `None` if
    /// it does not set it.
    pub fn text_of(&self, field: EditedField) -> Option<String> {
        fn text<T: ToString>(value: &Option<T>) -> String {
            value.as_ref().map(T::to_string).unwrap_or_default()
        }
        match field {
            EditedField::Title => self.title.clone(),
            EditedField::Kind => self.kind.map(|kind| kind.as_str().to_string()),
            EditedField::Priority => self.priority.map(|priority| priority.to_string()),
            EditedField::Points => self.points.as_ref().map(text),
            EditedField::Difficulty => self.difficulty.map(|difficulty| {
                let name = difficulty.map(Difficulty::as_str);
                name.unwrap_or_default().to_string()
            }),
            EditedField::Labels => self.labels.as_ref().map(|labels| labels.join(", ")),
            EditedField::ExternalRef => self.external_ref.as_ref().map(text),
            EditedField::DueOn => self.due_on.as_ref().map(text),
            EditedField::EstimateMinutes => self.estimate_minutes.as_ref().map(text),
            EditedField::SpentMinutes => self.spent_minutes.as_ref().map(text),
            EditedField::Machine => self.machine.as_ref().map(text),
            EditedField::BaseBranch => self.base_branch.as_ref().map(text),
            EditedField::Description => self.description.as_ref().map(text),
            EditedField::Acceptance => self.acceptance.as_ref().map(text),
        }
    }

    /// The same without the blanks around a text, and with none where nothing else is left.
    pub fn trimmed(self) -> Self {
        let trimmed = |text: String| text.trim().to_string();
        let said = |text: Option<String>| text.map(trimmed).filter(|text| !text.is_empty());
        let labels = |labels: Vec<String>| {
            let labels = labels.into_iter().map(trimmed);
            labels.filter(|label| !label.is_empty()).collect()
        };
        Self {
            title: self.title.map(trimmed),
            labels: self.labels.map(labels),
            external_ref: self.external_ref.map(said),
            due_on: self.due_on.map(said),
            machine: self.machine.map(said),
            base_branch: self.base_branch.map(said),
            description: self.description.map(said),
            acceptance: self.acceptance.map(said),
            ..self
        }
    }

    /// The names of the fields that it sets, as the human's editor shows them.
    pub fn fields(&self) -> Vec<&'static str> {
        [
            ("title", self.title.is_some()),
            ("kind", self.kind.is_some()),
            ("priority", self.priority.is_some()),
            ("points", self.points.is_some()),
            ("difficulty", self.difficulty.is_some()),
            ("labels", self.labels.is_some()),
            ("external_ref", self.external_ref.is_some()),
            ("due_on", self.due_on.is_some()),
            ("estimate_minutes", self.estimate_minutes.is_some()),
            ("spent_minutes", self.spent_minutes.is_some()),
            ("machine", self.machine.is_some()),
            ("base_branch", self.base_branch.is_some()),
            ("description", self.description.is_some()),
            ("acceptance", self.acceptance.is_some()),
            ("parent", self.parent.is_some()),
        ]
        .into_iter()
        .filter_map(|(field, is_set)| is_set.then_some(field))
        .collect()
    }

    pub fn validate(&self) -> Result<(), DomainError> {
        if self.title.as_deref().is_some_and(|it| it.trim().is_empty()) {
            return Err(DomainError::EmptyTitle);
        }
        if self.priority.is_some_and(|it| !(1..=5).contains(&it)) {
            return Err(DomainError::InvalidPriority);
        }
        if self.points.flatten().is_some_and(|points| points > 100) {
            return Err(DomainError::InvalidPoints);
        }
        Ok(())
    }
}

/// A field that is there sets something, if only that there is no value.
fn set<'de, T: Deserialize<'de>, D: Deserializer<'de>>(value: D) -> Result<Option<T>, D::Error> {
    T::deserialize(value).map(Some)
}

/// What the history keeps of an edit that has changed the description or the acceptance criteria.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditDetail {
    /// Those of the two that have changed, as they were before. `None` if there was no text.
    pub before: BTreeMap<EditedField, Option<String>>,
    /// Whether the human did it, which `item_event.by_human` says: it did not come from an agent
    /// that works for a board.
    #[serde(default)]
    pub by_human: bool,
}

impl EditDetail {
    /// What an edit of `item` that changes these fields replaces. `None` if that is neither of the
    /// two texts.
    pub fn of(item: &Item, changed: &[EditedField], by_human: bool) -> Option<Self> {
        let before: BTreeMap<_, _> = changed
            .iter()
            .filter_map(|field| match field {
                EditedField::Description => Some((*field, item.description.clone())),
                EditedField::Acceptance => Some((*field, item.acceptance.clone())),
                _ => None,
            })
            .collect();
        (!before.is_empty()).then_some(Self { before, by_human })
    }

    /// The same read again. `None` for an edit from before this was kept.
    pub fn read(payload: &str, by_human: bool) -> Option<Self> {
        let detail = serde_json::from_str::<Self>(payload).ok()?;
        (!detail.before.is_empty()).then_some(Self { by_human, ..detail })
    }
}

/// What the description or the acceptance criteria of an item have said since the work on it began,
/// and do not say any more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replaced {
    pub field: EditedField,
    /// `None` if there was no text.
    pub before: Option<String>,
    /// Who changed it then, and when.
    pub by_human: bool,
    pub at: String,
}

/// Every [`Replaced`] text of `item`, first the acceptance criteria and then the description, each
/// from the oldest to the newest.
///
/// What the same side has changed in several steps is one change, and its first text counts. A
/// field that says the same again as when the work began is left out.
///
/// A change by an agent stays until the item is accepted, however often its work begins anew. A
/// change by a human counts only since the work last began. What was changed before the item was
/// accepted is settled once it is accepted.
pub fn replaced_since_start(events: &[ItemEvent], item: &Item) -> Vec<Replaced> {
    let beginnings = work_beginnings(events);
    let accepted = since_acceptance(events);
    let human_since = beginnings.last().copied().unwrap_or(0).max(accepted);
    let agent_since = beginnings
        .iter()
        .copied()
        .find(|&at| at >= accepted)
        .unwrap_or(accepted);
    let mut all = Vec::new();
    for (field, now) in [
        (EditedField::Acceptance, &item.acceptance),
        (EditedField::Description, &item.description),
    ] {
        let mut replaced: Vec<Replaced> = Vec::new();
        for (index, event) in events.iter().enumerate() {
            let Some(edit) = &event.edit else { continue };
            let Some(before) = edit.before.get(&field) else {
                continue;
            };
            let since = if edit.by_human {
                human_since
            } else {
                agent_since
            };
            if index < since {
                continue;
            }
            let goes_on = |last: &Replaced| last.by_human == edit.by_human;
            if !replaced.last().is_some_and(goes_on) {
                replaced.push(Replaced {
                    field,
                    before: before.clone(),
                    by_human: edit.by_human,
                    at: event.at.clone(),
                });
            }
        }
        if replaced
            .first()
            .is_none_or(|first| says_the_same(&first.before, now))
        {
            continue;
        }
        let later = replaced.iter().skip(1).map(|next| next.before.clone());
        let after: Vec<Option<String>> = later.chain([now.clone()]).collect();
        let pairs = replaced.into_iter().zip(after);
        let real = pairs.filter(|(change, after)| !says_the_same(&change.before, after));
        all.extend(real.map(|(change, _)| change));
    }
    all
}

/// The index just after the item was last accepted.
fn since_acceptance(events: &[ItemEvent]) -> usize {
    let accepted = |event: &ItemEvent| event.to_status == Some(Status::Done);
    events.iter().rposition(accepted).map_or(0, |at| at + 1)
}

/// The events with which the work on the item began.
///
/// An item that comes back from Blocked or from Review goes on with the same work. If that counted
/// as a start, an agent that has changed its criteria would only have to be blocked or returned
/// once for nobody to hear of it. An item for another Machine is sent with its texts, and its agent
/// starts there later, so what changes in between has changed after the start as well.
fn work_beginnings(events: &[ItemEvent]) -> Vec<usize> {
    let mut began = Vec::new();
    let mut sent = None;
    for (index, event) in events.iter().enumerate() {
        let goes_on = matches!(
            event.from_status,
            Some(Status::InProgress | Status::Blocked | Status::Review)
        );
        match event.event_kind() {
            Some(EventKind::Dispatched) => {
                sent.get_or_insert(index);
            }
            Some(EventKind::DispatchFailed | EventKind::TakenBack) => sent = None,
            Some(EventKind::MoveUndone) => {}
            _ if event.to_status == Some(Status::InProgress) && !goes_on => {
                began.push(sent.take().unwrap_or(index));
            }
            _ => {}
        }
    }
    began
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{EditPayload, EventPayload};
    use Status::{Blocked, Done, InProgress, Ready, Review};

    fn event(kind: EventKind, from: Option<Status>, to: Option<Status>) -> ItemEvent {
        ItemEvent {
            id: 0,
            item_id: 1,
            at: "2026-12-26T00:00:00Z".to_string(),
            kind: kind.as_str().to_string(),
            from_status: from,
            to_status: to,
            note: None,
            rework: None,
            edit: None,
            extra_changes: None,
            from_machine: None,
        }
    }

    fn moved(from: Status, to: Status) -> ItemEvent {
        event(EventKind::Moved, Some(from), Some(to))
    }

    fn edited(field: EditedField, before: Option<&str>, by_human: bool) -> ItemEvent {
        let before = BTreeMap::from([(field, before.map(str::to_string))]);
        ItemEvent {
            edit: Some(EditDetail { before, by_human }),
            ..event(EventKind::Edited, Some(InProgress), Some(InProgress))
        }
    }

    fn by_agent(before: &str) -> ItemEvent {
        edited(EditedField::Acceptance, Some(before), false)
    }

    fn by_human(before: &str) -> ItemEvent {
        edited(EditedField::Acceptance, Some(before), true)
    }

    fn item(acceptance: Option<&str>) -> Item {
        serde_json::from_value(serde_json::json!({
            "id": 1, "board_id": 1, "key": "S-1", "kind": "task", "title": "upload",
            "description": "why", "acceptance": acceptance, "status": "review", "priority": 3,
            "labels": [], "created_at": "", "updated_at": "",
        }))
        .expect("an item")
    }

    /// What is said about an item whose criteria are `now`: each earlier text, and whether the
    /// human has changed it.
    fn said(events: Vec<ItemEvent>, now: &str) -> Vec<(String, bool)> {
        let replaced = replaced_since_start(&events, &item(Some(now))).into_iter();
        let said = replaced.map(|it| (it.before.unwrap_or_default(), it.by_human));
        said.collect()
    }

    fn texts(expected: &[(&str, bool)]) -> Vec<(String, bool)> {
        let expected = expected.iter();
        expected.map(|(text, by)| (text.to_string(), *by)).collect()
    }

    #[test]
    fn field_names_round_trip() {
        for field in EditedField::ALL {
            assert_eq!(EditedField::parse(field.as_str()), Some(field));
            let json = serde_json::to_value(field).expect("json");
            assert_eq!(json, field.as_str());
        }
        assert_eq!(EditedField::parse("fields updated"), None);
    }

    /// Every field, so that none is forgotten where they are written down one by one.
    #[test]
    fn an_edit_is_split_by_fields_and_put_onto_an_item() {
        let edit: ItemEdit = serde_json::from_value(serde_json::json!({
            "title": "download", "kind": "bug", "priority": 1, "points": 8, "difficulty": "hard",
            "labels": ["web", "api"], "external_ref": "GH-7", "due_on": "2027-02-01",
            "estimate_minutes": 90, "spent_minutes": 30, "machine": "mac",
            "description": "what", "acceptance": "- it works",
        }))
        .expect("an edit");
        let edit = ItemEdit {
            base_branch: Some(Some("dev".to_string())),
            ..edit
        };
        let texts = EditedField::ALL.map(|field| (field.as_str(), edit.text_of(field)));
        let of = |name: &str| {
            let (_, text) = texts.iter().find(|(field, _)| *field == name)?;
            text.as_deref()
        };
        assert!(texts.iter().all(|(_, text)| text.is_some()), "{texts:?}");
        let some = ["kind", "points", "difficulty", "labels", "estimate_minutes"];
        let expected = ["bug", "8", "hard", "web, api", "90"].map(Some);
        assert_eq!(some.map(of), expected);

        let none = ItemEdit::default();
        assert_eq!(edit.clone().only(&edit), edit);
        assert_eq!(edit.clone().except(&none), edit);
        assert_eq!(edit.clone().except(&edit), none);
        assert_eq!(edit.clone().only(&none), none);
        let title = ItemEdit {
            title: Some("another".to_string()),
            ..ItemEdit::default()
        };
        assert_eq!(edit.clone().only(&title).fields(), ["title"]);
        assert!(!edit.clone().except(&title).fields().contains(&"title"));

        let before = item(Some("fast"));
        let after = edit.clone().onto(before.clone());
        assert_eq!(edit.clone().without(&ItemEdit::of(&after)), none);
        let same = none.onto(before.clone());
        assert_eq!(ItemEdit::of(&same), ItemEdit::of(&before));
        // What is emptied is set as well.
        let empty = ItemEdit {
            acceptance: Some(None),
            ..ItemEdit::default()
        };
        assert_eq!(empty.text_of(EditedField::Acceptance).as_deref(), Some(""));
        assert_eq!(empty.text_of(EditedField::Title), None);
        assert_eq!(empty.onto(before).acceptance, None);
    }

    #[test]
    fn an_edit_keeps_only_the_texts_that_it_has_changed() {
        let before = item(Some("fast"));
        let after = Item {
            title: "download".to_string(),
            acceptance: Some("slow".to_string()),
            description: Some(" why\n".to_string()),
            ..before.clone()
        };
        let changed = EditedField::changed(&before, &after);
        assert_eq!(changed, [EditedField::Title, EditedField::Acceptance]);
        let detail = EditDetail::of(&before, &changed, true).expect("a text has changed");
        let payload = |detail: &EditDetail| {
            EventPayload::Edit(EditPayload {
                before: detail.before.clone(),
            })
            .to_json_for(EventKind::Edited)
        };
        assert_eq!(payload(&detail), r#"{"before":{"acceptance":"fast"}}"#);
        assert_eq!(EditDetail::read(&payload(&detail), true), Some(detail));

        assert_eq!(EditDetail::of(&before, &[EditedField::Title], true), None);
        let none = EditDetail::of(&item(None), &[EditedField::Acceptance], false);
        let none = none.expect("there was no text");
        let none = payload(&none);
        assert_eq!(none, r#"{"before":{"acceptance":null}}"#);
        for other in [r#"{"kind":"review"}"#, r#"{"before":{}}"#, "", "[]"] {
            assert_eq!(EditDetail::read(other, true), None, "{other}");
        }
    }

    #[test]
    fn only_what_was_changed_after_the_start_counts() {
        let start = || event(EventKind::Started, Some(Ready), Some(InProgress));
        let first = texts(&[("fast", false)]);
        assert_eq!(said(vec![start()], "fast"), []);
        assert_eq!(said(vec![by_agent("fast"), start()], "slow"), []);
        assert_eq!(said(vec![start(), by_agent("fast")], "slow"), first);
        // The same without an agent of the board.
        let by_hand = vec![moved(Ready, InProgress), by_agent("fast")];
        assert_eq!(said(by_hand, "slow"), first);
        // A human begins anew with what the criteria are by then.
        let human = vec![start(), by_human("fast"), moved(Ready, InProgress)];
        assert_eq!(said(human, "slow"), []);
    }

    #[test]
    fn a_change_by_an_agent_stays_until_the_item_is_accepted() {
        let start = || event(EventKind::Started, Some(Ready), Some(InProgress));
        let first = texts(&[("fast", false)]);
        for again in [
            moved(Ready, InProgress),
            event(EventKind::Started, Some(Ready), Some(InProgress)),
        ] {
            for restarts in 1..=3 {
                let mut events = vec![start(), by_agent("fast")];
                for _ in 0..restarts {
                    events.extend([moved(InProgress, Ready), again.clone()]);
                }
                assert_eq!(said(events, "slow"), first, "{restarts} restarts");
            }
        }
        for accepted in [
            moved(Review, Done),
            event(EventKind::Finalized, Some(Review), Some(Done)),
            event(EventKind::AutoAccepted, Some(Review), Some(Done)),
        ] {
            let opened = vec![
                start(),
                by_agent("fast"),
                accepted.clone(),
                moved(Done, InProgress),
            ];
            assert_eq!(said(opened.clone(), "slow"), [], "{accepted:?}");
            let mut changed_again = opened;
            changed_again.push(by_agent("slow"));
            assert_eq!(said(changed_again, "weaker"), texts(&[("slow", false)]));
        }
        // A human's change still begins anew when the work does.
        let mut human = vec![start(), by_human("fast"), moved(Review, Done)];
        human.extend([
            moved(Done, InProgress),
            moved(InProgress, Ready),
            moved(Ready, InProgress),
            by_human("slower"),
        ]);
        assert_eq!(said(human, "at all"), texts(&[("slower", true)]));
    }

    #[test]
    fn whoever_is_blocked_or_returned_goes_on_with_the_same_work() {
        let start = event(EventKind::Started, Some(Ready), Some(InProgress));
        for back in [
            event(EventKind::Unblocked, Some(Blocked), Some(InProgress)),
            event(EventKind::AgentSync, Some(Blocked), Some(InProgress)),
            event(EventKind::ReworkRequested, Some(Review), Some(InProgress)),
            event(
                EventKind::AutoReworkRequested,
                Some(Review),
                Some(InProgress),
            ),
            event(EventKind::Started, None, None),
            event(EventKind::Started, Some(InProgress), Some(InProgress)),
            event(EventKind::Started, Some(Review), Some(InProgress)),
            event(EventKind::MoveUndone, Some(Ready), Some(InProgress)),
        ] {
            let kind = format!("{} from {:?}", back.kind, back.from_status);
            let events = vec![start.clone(), by_agent("fast"), back];
            assert_eq!(said(events, "slow"), texts(&[("fast", false)]), "{kind}");
        }
    }

    #[test]
    fn an_item_for_another_machine_begins_with_what_was_sent() {
        let sent = || event(EventKind::Dispatched, None, None);
        let start = || event(EventKind::Started, Some(Ready), Some(InProgress));
        let failed = || event(EventKind::DispatchFailed, None, None);
        let first = texts(&[("fast", true)]);
        let meanwhile = vec![sent(), by_human("fast"), start()];
        assert_eq!(said(meanwhile, "slow"), first);
        let before = vec![by_human("fast"), sent(), start()];
        assert_eq!(said(before, "slow"), []);
        let sent_again = vec![sent(), failed(), by_human("fast"), sent(), start()];
        assert_eq!(said(sent_again, "slow"), []);
        let started_here = vec![sent(), failed(), by_human("fast"), start()];
        assert_eq!(said(started_here, "slow"), []);
    }

    #[test]
    fn several_edits_are_told_apart_by_who_made_them() {
        let steps = vec![by_agent("a"), by_agent("b"), by_human("c"), by_human("d")];
        assert_eq!(said(steps, "e"), texts(&[("a", false), ("c", true)]));
        // Somebody has put it back.
        assert_eq!(said(vec![by_agent("a"), by_human("b")], "a"), []);
        let back_and_on = vec![by_agent("a"), by_agent("b"), by_human("a")];
        assert_eq!(said(back_and_on, "c"), texts(&[("a", true)]));

        let events = [
            edited(EditedField::Description, Some("because"), false),
            edited(EditedField::Acceptance, None, false),
        ];
        let both = replaced_since_start(&events, &item(Some("slow")));
        let both: Vec<_> = both.iter().map(|it| (it.field, &it.before)).collect();
        let because = Some("because".to_string());
        assert_eq!(
            both,
            [
                (EditedField::Acceptance, &None),
                (EditedField::Description, &because)
            ]
        );
    }
}
