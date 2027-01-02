//! What a click can hit, and where that is on the screen.
//!
//! Only drawing knows how lists and columns are scrolled and how many lines an entry takes.
//! So it notes the places here, and the mouse looks them up: a click always hits what the
//! human sees.

use crossterm::event::{KeyCode, KeyModifiers};
use ratatui::layout::{Position, Rect};

use super::forms::{
    LinkField, NewItemField, ReworkField, SprintEditField, SprintField, StartField,
};
use super::machine_form::MachineField;
use super::push::PushField;
use super::view::Modal;

/// A field or button of a form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormField {
    Start(StartField),
    Link(LinkField),
    Rework(ReworkField),
    NewItem(NewItemField),
    Sprint(SprintField),
    SprintEdit(SprintEditField),
    Push(PushField),
    Machine(MachineField),
}

impl FormField {
    /// The overlay whose form this field belongs to.
    pub fn modal(self) -> Modal {
        match self {
            Self::Start(_) => Modal::StartForm,
            Self::Link(_) => Modal::LinkForm,
            Self::Rework(_) => Modal::ReworkForm,
            Self::NewItem(_) => Modal::NewItem,
            Self::Sprint(_) => Modal::SprintForm,
            Self::SprintEdit(_) => Modal::SprintEditForm,
            Self::Push(_) => Modal::Push,
            Self::Machine(_) => Modal::MachineForm,
        }
    }

    /// Whether text is typed right into it. Enter has nothing to open or change there and
    /// only goes on to the next field.
    pub(super) fn is_typed_into(self) -> bool {
        match self {
            Self::Start(_) => false,
            Self::Link(field) => field != LinkField::Link,
            // Enter opens its text in `$EDITOR`.
            Self::Rework(_) => false,
            Self::NewItem(field) => matches!(
                field,
                NewItemField::Title | NewItemField::Points | NewItemField::Labels
            ),
            Self::Sprint(field) => matches!(field, SprintField::Days | SprintField::Goal),
            Self::SprintEdit(field) => field != SprintEditField::Save,
            Self::Push(_) => false,
            // Enter opens the list of the colours.
            Self::Machine(field) => field == MachineField::Alias,
        }
    }
}

/// The fields of the form on top as the last frame drew them, so that the wheel knows
/// what it scrolls.
#[derive(Debug, Clone, Default)]
pub struct FormView {
    /// The fields in the order of their rows, without the header.
    pub fields: Vec<FormField>,
    /// The first row that is on the screen.
    pub top: u16,
    /// How many rows fit below the header.
    pub visible: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// A card, by the index of its column and its row there.
    Card(usize, usize),
    /// The title of a column, its frame and where it has no card.
    Column(usize),
    /// The arrow beside the columns that leads to the nearest hidden one on the left, for -1, or
    /// on the right, for 1.
    Arrow(isize),
    /// An entry in the list of an overlay, by its row there.
    Entry(usize),
    Field(FormField),
    /// The text of an overlay that has no other field. Keys are typed right into it, and a click
    /// opens the Text Box.
    Input,
    /// The text in the Text Box, where a click puts the cursor.
    Text,
    /// `⋯ More` in the last line, which opens the list of all that can be done now.
    More,
    /// What the header says about the work that is not pushed.
    Push,
    /// A row of the scroll bar in the dialog about a push, and the last row there.
    Scroll(u16, u16),
    /// A button that belongs to no form, or a hint in the footer: one click is this key, which
    /// may ask first. There is nothing to select.
    Key(KeyCode, KeyModifiers),
}

impl Target {
    /// The index of the column of the board that it is in.
    pub(super) fn column(self) -> Option<usize> {
        match self {
            Self::Card(column, _) | Self::Column(column) => Some(column),
            Self::Arrow(_)
            | Self::Entry(_)
            | Self::Field(_)
            | Self::Input
            | Self::Text
            | Self::More
            | Self::Push
            | Self::Scroll(..)
            | Self::Key(..) => None,
        }
    }
}

/// All that the last frame has for a click. While an overlay is open, that is only what is
/// in the topmost one.
#[derive(Debug, Clone, Default)]
pub struct Targets(Vec<(Rect, Target)>);

impl Targets {
    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn add(&mut self, area: Rect, target: Target) {
        self.0.push((area, target));
    }

    /// Whether anything on the screen does this.
    pub fn has(&self, target: Target) -> bool {
        self.0.iter().any(|(_, it)| *it == target)
    }

    /// The first and the last entry on the screen of the list in the overlay on top.
    pub fn entries(&self) -> Option<(usize, usize)> {
        let rows = self.0.iter().filter_map(|(_, target)| match target {
            Target::Entry(row) => Some(*row),
            _ => None,
        });
        Some((rows.clone().min()?, rows.max()?))
    }

    /// What is in this cell. A card is in its column too, so the first one added counts.
    pub fn at(&self, x: u16, y: u16) -> Option<Target> {
        let mut targets = self.0.iter();
        let found = targets.find(|(area, _)| area.contains(Position { x, y }));
        found.map(|(_, target)| *target)
    }
}
