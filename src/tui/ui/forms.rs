//! Modal forms and the dropdown picker. `asks` stands for `BoardView::asks_to_discard`.

use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Margin, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Borders, Cell, ListItem, Padding, Paragraph, Row, Table,
};

use super::i18n::{fill, tr};
use super::machines::color_with;
use super::marks::MACHINE;
use super::text_box::draw_edit_button;
use super::theme::{cyan, gray, green, muted_text, priority_color, red, yellow};
use super::wrap::wrapped;
use super::{
    active_style, active_text, centered_rect_fixed, clear_popup, discard_question, draw_popup_list,
    fit_line, keep_in_range, max_scroll, padded, translate_in,
};
use crate::service::Recipient;
use crate::tui::app::{
    BoardView, Dropdown, DropdownTarget, FormField, FormView, LinkField, LinkForm, Modal,
    NewItemField, NewItemForm, NoteAction, NoteForm, PromptForm, RenameForm, ReworkField,
    ReworkForm, SprintEditField, SprintEditForm, SprintField, SprintForm, SprintMode, StartField,
    StartForm, StartMode, Target,
};

/// The button that sends a Rework. What the form says about an archived item names it as well.
pub const SEND_REWORK: &str = "[ Return for rework ]";

/// Why the form of `modal` was not submitted, in lines that fit `width`, in the colour
/// of errors. While another Machine has not answered, that it waits for it.
pub(super) fn problem_lines(view: &BoardView, modal: Modal, width: u16) -> Vec<Line<'static>> {
    let (text, color) = match (view.form_waits(modal), view.form_problem_text(modal)) {
        (Some(waits), _) => (waits.clone(), yellow()),
        (None, Some(text)) => (text, red()),
        (None, None) => return Vec::new(),
    };
    let style = Style::default().fg(color);
    let lines = text
        .lines()
        .map(|line| Line::styled(line.to_string(), style));
    wrapped(lines, usize::from(width.max(1)))
}

/// How many rows the reason may take in a form with `inner` rows, keeping `reserve` rows
/// for the rest of the form.
pub(super) fn problem_rows(lines: &[Line<'static>], inner: u16, reserve: u16) -> u16 {
    let lines = u16::try_from(lines.len()).unwrap_or(u16::MAX);
    lines.min(inner.saturating_sub(reserve))
}

/// Draw the reason in `area`, scrolled with the wheel or PgUp/PgDn. Returns whether there
/// is more of it than fits.
pub(super) fn draw_problem(
    frame: &mut Frame,
    view: &BoardView,
    modal: Modal,
    lines: &[Line<'static>],
    area: Rect,
) -> bool {
    if area.height == 0 || lines.is_empty() {
        return false;
    }
    let last = max_scroll(lines, area.height);
    let offset = view.problem_offset(modal, last);
    let paragraph = Paragraph::new(lines.to_vec()).scroll((offset, 0));
    frame.render_widget(paragraph, area);
    last > 0
}

pub(super) fn draw_new_item_modal(
    frame: &mut Frame,
    view: &BoardView,
    form: &NewItemForm,
    asks: bool,
    area: Rect,
) -> bool {
    let width = area.width.saturating_sub(8).min(100);
    let problem = problem_lines(view, Modal::NewItem, width.saturating_sub(2));
    let problem_count = u16::try_from(problem.len()).unwrap_or(u16::MAX);
    let (title, submit) = match form.edited_key() {
        Some(key) => (fill("Edit {}", &[key]), "[ Save ]"),
        None => (tr("New item").to_string(), "[ Create item ]"),
    };
    let fields: Vec<NewItemField> = NewItemField::INPUTS
        .into_iter()
        .filter(|field| form.has(*field))
        .collect();
    // The frame, the header and the button below its line.
    let rows = u16::try_from(fields.len()).unwrap_or(u16::MAX) + 5;
    let height = area.height.min(rows.saturating_add(problem_count));
    let popup = centered_rect_fixed(width, height, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {title} "))
        .title_bottom(discard_question(asks));
    let inner = block.inner(popup);
    clear_popup(frame, popup);
    frame.render_widget(block, popup);

    let priority_style = if form.field == NewItemField::Priority {
        // On the background of the active field, only its own colour is readable.
        Style::default()
    } else {
        Style::default().fg(priority_color(form.priority))
    };
    let row = |field: NewItemField| {
        let chosen = |choice: &str| Cell::from(format!("{choice} ▾"));
        let typed = |text: &str| Cell::from(text_value(form, field, text));
        let (label, value) = match field {
            NewItemField::Title => ("Title", typed(&form.title)),
            NewItemField::Kind => ("Kind", chosen(tr(form.kind.label()))),
            NewItemField::Priority => {
                let priority = Span::styled(form.priority.to_string(), priority_style);
                let value = Line::from(vec![priority, Span::raw(" ▾")]);
                ("Priority", value.into())
            }
            NewItemField::Sprint => ("Sprint", chosen(tr(form.sprint.label()))),
            NewItemField::Points => ("Points", typed(&form.points)),
            NewItemField::Difficulty => ("Difficulty", chosen(&form.difficulty_label())),
            NewItemField::Labels => ("Labels", typed(&form.labels)),
            NewItemField::Description => ("Description", long_preview(&form.description).into()),
            NewItemField::Acceptance => ("Acceptance", long_preview(&form.acceptance).into()),
            NewItemField::Create => ("", Cell::default()),
        };
        form_row(label, value, form.field == field)
    };
    let rows = fields.iter().copied().map(row).collect();
    let fields: Vec<FormField> = fields.into_iter().map(FormField::NewItem).collect();
    let focused = (form.field != NewItemField::Create).then_some(FormField::NewItem(form.field));
    let waits = view.form_waits(Modal::NewItem).is_some();
    let create_style = if form.field == NewItemField::Create && !waits {
        active_style()
    } else {
        Style::default().fg(gray())
    };
    let button = Button {
        target: Target::Field(FormField::NewItem(NewItemField::Create)),
        label: tr(submit),
        style: create_style,
    };
    let need = problem_rows(&problem, inner.height, 1 + 2);
    if need > 0 {
        let [fields_area, problem_area, button_area] = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Min(2),
                Constraint::Length(need),
                Constraint::Length(1),
            ])
            .areas(inner);
        draw_fields(frame, view, &fields, focused, rows, 13, fields_area);
        let overflow = draw_problem(frame, view, Modal::NewItem, &problem, problem_area);
        draw_button(frame, view, button, button_area);
        return overflow;
    }
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(0), Constraint::Length(2)])
        .split(inner);
    draw_fields(frame, view, &fields, focused, rows, 13, chunks[0]);
    let line = Block::default()
        .borders(Borders::TOP)
        .border_type(BorderType::Rounded);
    draw_button(frame, view, button, line.inner(chunks[1]));
    frame.render_widget(line, chunks[1]);
    false
}

fn text_value(form: &NewItemForm, field: NewItemField, value: &str) -> String {
    if form.field == field {
        format!("{value}_")
    } else {
        value.to_string()
    }
}

pub(super) fn form_row(
    label: &'static str,
    value: impl Into<Cell<'static>>,
    active: bool,
) -> Row<'static> {
    let style = if active {
        active_style()
    } else {
        Style::default()
    };
    Row::new(vec![Cell::from(tr(label).to_string()), value.into()]).style(style)
}

fn form_header() -> Row<'static> {
    Row::new(["FIELD", "VALUE"].map(tr)).style(Style::default().fg(muted_text()))
}

fn long_preview(text: &str) -> String {
    if text.trim().is_empty() {
        return tr("(empty)").to_string();
    }

    let lines = text.lines().count();
    let first = text.lines().next().unwrap_or("");
    let mut preview = fit_line(Line::from(first.to_string()), 46).to_string();
    if lines > 1 {
        preview.push_str(&fill("  ({} lines)", &[lines.to_string()]));
    }
    preview
}

pub(super) fn draw_dropdown(frame: &mut Frame, view: &BoardView, dropdown: &Dropdown, area: Rect) {
    if dropdown.options.is_empty() {
        return;
    }

    // The agent list is long: the popup is no higher than the screen, and the list scrolls.
    let widest = dropdown
        .options
        .iter()
        .map(|option| Span::raw(option).width())
        .max()
        .unwrap_or(0);
    let width = (widest as u16 + 8).clamp(24, 44).min(area.width);
    let rows = (dropdown.options.len() as u16).min(area.height.saturating_sub(4).max(3));
    let popup = centered_rect_fixed(width, rows + 2, area);
    clear_popup(frame, popup);

    let has_colors = dropdown.target == DropdownTarget::MachineColor;
    let items = dropdown
        .options
        .iter()
        .enumerate()
        .map(|(index, option)| {
            let cursor = index == dropdown.selected;
            let current = index == dropdown.current;
            let style = if current {
                // The value the form already holds stays marked while the
                // cursor moves, so it is clear what Enter will change.
                Style::default().fg(cyan()).add_modifier(Modifier::BOLD)
            } else if cursor {
                Style::default().add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            let pointer = if cursor { "▸ " } else { "  " };
            let check = if current { "  ✓" } else { "" };
            let option_style = match option_color(view, dropdown.target, index, option) {
                Some(color) => style.fg(color),
                None => style,
            };
            let sign = if has_colors { MACHINE.symbol } else { "" };
            ListItem::new(Line::from(vec![
                Span::styled(pointer, style),
                Span::styled(format!("{sign}{option}"), option_style),
                Span::styled(check, style),
            ]))
        })
        .collect::<Vec<_>>();

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {} ", tr(dropdown.title)));
    let (modal, selected) = (Modal::Dropdown, Some(dropdown.selected));
    draw_popup_list(frame, view, modal, block, items, selected, popup);
}

/// The colour of its own that an option of a list has, where it stands for one.
fn option_color(
    view: &BoardView,
    target: DropdownTarget,
    index: usize,
    option: &str,
) -> Option<Color> {
    match target {
        DropdownTarget::NewItem(NewItemField::Priority) => Some(priority_color(index as u8 + 1)),
        DropdownTarget::NewItem(_) | DropdownTarget::AgentKind => None,
        DropdownTarget::MachineColor => {
            let form = view.machine_form.as_ref()?;
            // The first one leaves it to the board, and the last one is a number to be written.
            let chosen = option.parse().ok();
            let has_color = index == 0 || chosen.is_some();
            has_color.then(|| color_with(view, &form.machine, chosen))
        }
    }
}

pub(super) fn draw_start_form(
    frame: &mut Frame,
    view: &BoardView,
    form: &StartForm,
    area: Rect,
) -> bool {
    const FIELDS: u16 = 4;
    // What the items wait for needs more room than the fields.
    let has_machine = form.plan.iter().any(|planned| planned.has_machine());
    let width = if form.plan.len() > 1 || form.only_queues() || has_machine {
        area.width.saturating_sub(4).min(70)
    } else {
        // Usually narrow, beside the board, but a narrow window gets the room it has.
        area.width
            .saturating_sub(40)
            .max(area.width.min(40))
            .min(70)
    };
    let problem = problem_lines(view, Modal::StartForm, width.saturating_sub(2));
    let problem_count = u16::try_from(problem.len()).unwrap_or(u16::MAX);
    let error_want = problem_count.min(area.height.saturating_sub(5));
    let plan_room = area
        .height
        .saturating_sub(FIELDS + 4)
        .min(area.height.saturating_sub(6 + error_want));
    let plan = start_plan_lines(
        view,
        form,
        usize::from(width.saturating_sub(2)),
        // With the frame, the button and a blank line.
        usize::from(plan_room),
    );
    let plan_height = u16::try_from(plan.len()).unwrap_or(u16::MAX);
    let gap = u16::from(plan_height > 0);
    let height = plan_height
        .saturating_add(gap + FIELDS + 3 + error_want)
        .min(area.height);
    let popup = centered_rect_fixed(width, height, area);
    let to_start = form.keys_to_start();
    let keys = to_start.join(", ");
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(match form.mode {
            StartMode::Start if to_start.len() > 1 => format!(
                " {}: {keys} ",
                fill("Start {} marked item(s)", &[to_start.len().to_string()])
            ),
            StartMode::Start => format!(" {} ", fill("Start {}", &[&keys])),
            StartMode::Review => format!(" {} ", fill("Review {}", &[&keys])),
        });
    let inner = block.inner(popup);
    clear_popup(frame, popup);
    frame.render_widget(block, popup);

    let need = problem_rows(&problem, inner.height, plan_height + gap + 2 + 1);
    let chunks = if need > 0 {
        Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(plan_height),
                Constraint::Length(gap),
                Constraint::Min(2),
                Constraint::Length(need),
                Constraint::Length(1),
            ])
            .split(inner)
    } else {
        Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(plan_height),
                Constraint::Length(gap),
                Constraint::Min(0),
                Constraint::Length(1),
            ])
            .split(inner)
    };
    frame.render_widget(Paragraph::new(plan), chunks[0]);

    let mut agent_value = match &form.fallback {
        Some(fallback) => fill(
            "{} ({} if its quota is short)",
            &[&form.agent_kind, fallback],
        ),
        None => form.agent_kind.clone(),
    };
    if form.field == StartField::Agent {
        agent_value.push_str(" ▾");
    }
    let rows = vec![
        form_row("Agent", agent_value, form.field == StartField::Agent),
        form_row(
            "Dry run",
            if form.dry_run {
                tr("yes").to_string()
            } else {
                tr("no").to_string()
            },
            form.field == StartField::DryRun,
        ),
    ];
    let fields = [StartField::Agent, StartField::DryRun].map(FormField::Start);
    let focused = (form.field != StartField::Start).then_some(FormField::Start(form.field));
    draw_fields(frame, view, &fields, focused, rows, 10, chunks[2]);

    let button_style = if form.field == StartField::Start {
        active_style()
    } else {
        Style::default().fg(gray())
    };
    let button = if form.only_queues() {
        "[ Queue ]"
    } else {
        "[ Start ]"
    };
    let button = Button {
        target: Target::Field(FormField::Start(StartField::Start)),
        label: tr(button),
        style: button_style,
    };
    if need > 0 {
        let overflow = draw_problem(frame, view, Modal::StartForm, &problem, chunks[3]);
        draw_button(frame, view, button, chunks[4]);
        overflow
    } else {
        draw_button(frame, view, button, chunks[3]);
        false
    }
}

/// Which items start now and what the others wait for, in at most `room` lines. A single
/// item that just starts on this computer needs no explanation.
fn start_plan_lines(
    view: &BoardView,
    form: &StartForm,
    width: usize,
    room: usize,
) -> Vec<Line<'static>> {
    if room == 0 {
        return Vec::new();
    }
    if let [only] = &form.plan[..]
        && only.starts_now()
        && !only.has_machine()
    {
        return Vec::new();
    }
    let key_width = form.plan.iter().map(|planned| planned.key.len()).max();
    let mut lines = Vec::with_capacity(form.plan.len());
    for planned in &form.plan {
        let key = padded(&planned.key, key_width.unwrap_or_default());
        let color = if planned.starts_now() {
            green()
        } else {
            gray()
        };
        let mut outlook = translate_in(view, &planned.outlook());
        if let Some(chosen) = planned.chosen() {
            outlook = format!("{outlook} · {}", translate_in(view, &chosen));
        }
        let outlook = Span::styled(outlook, Style::default().fg(color));
        let line = Line::from(vec![Span::raw(format!("{key}  ")), outlook]);
        lines.push(fit_line(line, width));
    }
    if lines.len() > room {
        let shown = room.saturating_sub(1);
        let more = (lines.len() - shown).to_string();
        lines.truncate(shown);
        lines.push(Line::from(fill("… {} more", &[more])));
    }
    lines
}

pub(super) fn draw_link_form(
    frame: &mut Frame,
    view: &BoardView,
    form: &LinkForm,
    asks: bool,
    area: Rect,
) -> bool {
    let width = area
        .width
        .saturating_sub(30)
        .min(76)
        .max(area.width.min(44));
    let problem = problem_lines(view, Modal::LinkForm, width.saturating_sub(2));
    let problem_count = u16::try_from(problem.len()).unwrap_or(u16::MAX);
    let height = 9u16.saturating_add(problem_count).min(area.height);
    let popup = centered_rect_fixed(width, height, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {} {} ", tr("Link"), form.item_key))
        .title_bottom(discard_question(asks));
    let inner = block.inner(popup);
    clear_popup(frame, popup);
    frame.render_widget(block, popup);

    let rows = vec![
        form_row(
            "Workspace",
            active_text(form.field == LinkField::Workspace, &form.workspace),
            form.field == LinkField::Workspace,
        ),
        form_row(
            "Tab",
            active_text(form.field == LinkField::Tab, &form.tab),
            form.field == LinkField::Tab,
        ),
        form_row(
            "Pane",
            active_text(form.field == LinkField::Pane, &form.pane),
            form.field == LinkField::Pane,
        ),
        form_row(
            "Agent",
            active_text(form.field == LinkField::Agent, &form.agent),
            form.field == LinkField::Agent,
        ),
    ];
    let fields = [
        LinkField::Workspace,
        LinkField::Tab,
        LinkField::Pane,
        LinkField::Agent,
    ]
    .map(FormField::Link);
    let focused = (form.field != LinkField::Link).then_some(FormField::Link(form.field));

    let button_style = if form.field == LinkField::Link {
        active_style()
    } else {
        Style::default().fg(gray())
    };
    let button = Button {
        target: Target::Field(FormField::Link(LinkField::Link)),
        label: tr("[ Link ]"),
        style: button_style,
    };
    let need = problem_rows(&problem, inner.height, 1 + 2);
    if need > 0 {
        let [fields_area, problem_area, button_area] = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Min(2),
                Constraint::Length(need),
                Constraint::Length(1),
            ])
            .areas(inner);
        draw_fields(frame, view, &fields, focused, rows, 12, fields_area);
        let overflow = draw_problem(frame, view, Modal::LinkForm, &problem, problem_area);
        draw_button(frame, view, button, button_area);
        return overflow;
    }
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(0), Constraint::Length(1)])
        .split(inner);
    draw_fields(frame, view, &fields, focused, rows, 12, chunks[0]);
    draw_button(frame, view, button, chunks[1]);
    false
}

pub(super) fn note_title(form: &NoteForm) -> String {
    let title = match form.action {
        NoteAction::Block => tr("Block"),
        NoteAction::Unblock => tr("Unblock"),
    };
    format!("{title} {}", form.item_key)
}

pub(super) fn draw_note_form(
    frame: &mut Frame,
    view: &BoardView,
    form: &NoteForm,
    asks: bool,
    area: Rect,
) -> bool {
    let title = note_title(form);
    let label = match form.action {
        NoteAction::Block => tr("Reason"),
        NoteAction::Unblock => tr("Note"),
    };
    let label = format!("{label}:");
    draw_text_form(
        frame,
        view,
        TextForm {
            modal: Modal::NoteForm,
            width: 60,
            title: &title,
            label: &label,
            text: &form.text,
            asks,
        },
        area,
    )
}

/// A form with nothing but one text.
struct TextForm<'a> {
    modal: Modal,
    width: u16,
    title: &'a str,
    label: &'a str,
    text: &'a str,
    asks: bool,
}

/// A form with nothing but one text. It grows with the text, and once that is
/// taller than the screen it shows the end, where typing goes on. A click on the text, its
/// label or the button below it opens the Text Box.
fn draw_text_form(frame: &mut Frame, view: &BoardView, form: TextForm<'_>, area: Rect) -> bool {
    /// Borders and the label.
    const AROUND_THE_TEXT: u16 = 3;

    let TextForm {
        modal,
        width,
        title,
        label,
        text,
        asks,
    } = form;
    let width = width.min(area.width);
    let inner_width = width.saturating_sub(2);
    let problem = problem_lines(view, modal, inner_width);
    let problem_count = u16::try_from(problem.len()).unwrap_or(u16::MAX);
    let text = long_text(true, text, inner_width);
    let base = line_count(&text).max(2).saturating_add(AROUND_THE_TEXT);
    let height = if problem.is_empty() {
        base.min(area.height.saturating_sub(4).max(5))
            .min(area.height)
    } else {
        base.saturating_add(problem_count).min(area.height)
    };
    let popup = centered_rect_fixed(width, height, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {title} "))
        .title_bottom(discard_question(asks));
    let inner = block.inner(popup);
    clear_popup(frame, popup);
    frame.render_widget(block, popup);
    let add_target = |label: Rect, text: Rect| {
        // From border to border, like the fields of the other forms.
        let place = label.union(text).outer(Margin::new(1, 0));
        view.targets.borrow_mut().add(place, Target::Input);
    };
    draw_edit_button(frame, view, asks, popup, area);

    let need = problem_rows(&problem, inner.height, 1 + 1);
    if need > 0 {
        let [label_area, text_area, problem_area] = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Min(1),
                Constraint::Length(need),
            ])
            .areas(inner);
        frame.render_widget(Paragraph::new(label), label_area);
        let above = max_scroll(&text, text_area.height);
        frame.render_widget(Paragraph::new(text).scroll((above, 0)), text_area);
        add_target(label_area, text_area);
        return draw_problem(frame, view, modal, &problem, problem_area);
    }
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(1)])
        .split(inner);
    frame.render_widget(Paragraph::new(label), chunks[0]);
    let above = max_scroll(&text, chunks[1].height);
    frame.render_widget(Paragraph::new(text).scroll((above, 0)), chunks[1]);
    add_target(chunks[0], chunks[1]);
    false
}

/// The rows of a form below its header, each of which a click selects. The labels take
/// `label_width` columns. When the window is too low for all of them, the rows scroll:
/// the field in `focused` is always on the screen, and the wheel scrolls the rest.
pub(super) fn draw_fields(
    frame: &mut Frame,
    view: &BoardView,
    fields: &[FormField],
    focused: Option<FormField>,
    rows: Vec<Row<'static>>,
    label_width: u16,
    area: Rect,
) {
    let Some(modal) = fields.first().map(|field| field.modal()) else {
        return;
    };
    let total = u16::try_from(fields.len()).unwrap_or(u16::MAX);
    let visible = area.height.saturating_sub(1).min(total);
    let max_top = total.saturating_sub(visible);
    let stored = view.form_scroll.borrow().get(&modal).copied().unwrap_or(0);
    let mut top = if visible == 0 { 0 } else { stored.min(max_top) };
    if visible > 0
        && let Some(focused) = focused
        && let Some(index) = fields.iter().position(|field| *field == focused)
    {
        let index = u16::try_from(index).unwrap_or(u16::MAX);
        if index < top {
            top = index;
        } else if index >= top + visible {
            top = index + 1 - visible;
        }
    }
    top = top.min(max_top);
    view.form_scroll.borrow_mut().insert(modal, top);
    *view.form_view.borrow_mut() = Some(FormView {
        fields: fields.to_vec(),
        top,
        visible,
    });

    let end = usize::from((top + visible).min(total));
    let start = usize::from(top).min(end);
    let shown_fields = &fields[start..end];
    {
        let mut targets = view.targets.borrow_mut();
        for (field, row) in shown_fields.iter().zip(area.rows().skip(1)) {
            targets.add(row, Target::Field(*field));
        }
    }
    if area.height == 0 {
        return;
    }
    let shown_rows = rows.into_iter().skip(start).take(end - start);
    let table = Table::new(
        shown_rows,
        [Constraint::Length(label_width), Constraint::Min(0)],
    )
    .header(form_header())
    .column_spacing(2);
    frame.render_widget(table, area);
}

/// What a click on `label` does, below the fields of a form or below a list.
pub(super) struct Button {
    pub target: Target,
    pub label: &'static str,
    pub style: Style,
}

/// The label is in the middle of `area`. Only that can be clicked, and not what is next to it.
fn draw_button(frame: &mut Frame, view: &BoardView, button: Button, area: Rect) {
    draw_buttons(frame, view, &[button], area);
}

/// The same with several ones next to each other.
pub(super) fn draw_buttons(frame: &mut Frame, view: &BoardView, buttons: &[Button], area: Rect) {
    const GAP: u16 = 2;

    let width = |button: &Button| {
        let width = Span::raw(button.label).width();
        u16::try_from(width).unwrap_or(u16::MAX)
    };
    let gaps = GAP * (buttons.len() as u16).saturating_sub(1);
    let all = buttons.iter().map(width).sum::<u16>() + gaps;
    let mut left = (area.width / 2).saturating_sub(all / 2);
    let mut targets = view.targets.borrow_mut();
    for button in buttons {
        let place = Rect {
            x: area.x + left.min(area.width),
            width: width(button).min(area.width.saturating_sub(left)),
            ..area
        };
        frame.render_widget(Span::styled(button.label, button.style), place);
        targets.add(place, button.target);
        left += width(button) + GAP;
    }
}

/// The text of an input that takes several lines, in lines of at most `width` columns.
fn long_text(writing: bool, text: &str, width: u16) -> Vec<Line<'static>> {
    let text = active_text(writing, text);
    wrapped(text.lines().map(Line::raw), usize::from(width))
}

fn line_count(lines: &[Line<'_>]) -> u16 {
    u16::try_from(lines.len()).unwrap_or(u16::MAX)
}

/// The reason can be a whole review, so this form takes as much room as it
/// needs and scrolls beyond that.
pub(super) fn draw_rework_form(
    frame: &mut Frame,
    view: &BoardView,
    form: &ReworkForm,
    asks: bool,
    area: Rect,
) -> bool {
    /// Borders, the recipient with a blank line, a blank line and the button.
    const AROUND_THE_REASON: u16 = 6;

    let width = area.width.saturating_sub(8).min(100);
    let text_width = width.saturating_sub(4);
    let writing = form.field == ReworkField::Reason;
    let problem = problem_lines(view, Modal::ReworkForm, text_width);
    let problem_count = u16::try_from(problem.len()).unwrap_or(u16::MAX);
    let reason = if form.text.is_empty() {
        let hint = tr("(empty: type the reason, or write it in $EDITOR)");
        let hint = Span::styled(hint, Style::default().fg(muted_text()));
        wrapped([Line::from(hint)], usize::from(text_width))
    } else {
        long_text(writing, &form.text, text_width)
    };

    let base = line_count(&reason).max(5).saturating_add(AROUND_THE_REASON);
    let height = if problem.is_empty() {
        base.min(area.height.saturating_sub(4).max(7))
            .min(area.height)
    } else {
        base.saturating_add(problem_count).min(area.height)
    };
    let popup = centered_rect_fixed(width, height, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .padding(Padding::horizontal(1))
        .title(format!(" {} {} ", tr("Rework"), form.item_key))
        .title_bottom(discard_question(asks));
    let inner = block.inner(popup);
    clear_popup(frame, popup);
    frame.render_widget(block, popup);

    let need = problem_rows(&problem, inner.height, 3);
    let chunks = if need > 0 {
        let recipient_rows = if inner.height >= need.saturating_add(4) {
            2
        } else {
            1
        };
        Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(recipient_rows),
                Constraint::Min(1),
                Constraint::Length(need),
                Constraint::Length(1),
            ])
            .split(inner)
    } else {
        Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(2),
                Constraint::Min(1),
                Constraint::Length(1),
                Constraint::Length(1),
            ])
            .split(inner)
    };
    let recipient = match &form.recipient {
        Recipient::Linked(agent) => fill("To: {} (still running)", &[agent]),
        Recipient::New => tr("To: a new agent, with all earlier reasons").to_string(),
        Recipient::Replaced(other) => fill(
            "To: a new agent, with all earlier reasons ({} is another agent)",
            &[other],
        ),
        Recipient::Elsewhere(machine) => fill("To: the agent on {}", &[view.display_name(machine)]),
        Recipient::InsteadOf(machine) => fill(
            "To: a new agent on another machine, because {} is away",
            &[view.display_name(machine)],
        ),
        Recipient::AsFoundOn(machine) => fill(
            "To: its agent, or a new one if {} finds none",
            &[view.display_name(machine)],
        ),
    };
    frame.render_widget(Paragraph::new(recipient), chunks[0]);

    let last = max_scroll(&reason, chunks[1].height);
    let offset = keep_in_range(&form.scroll, last);
    frame.render_widget(Paragraph::new(reason).scroll((offset, 0)), chunks[1]);
    // From border to border, like the fields of the other forms.
    let place = chunks[1].outer(Margin::new(1, 0));
    let field = Target::Field(FormField::Rework(ReworkField::Reason));
    view.targets.borrow_mut().add(place, field);

    let button_style = if writing || view.form_waits(Modal::ReworkForm).is_some() {
        Style::default().fg(gray())
    } else {
        active_style()
    };
    let button = Button {
        target: Target::Field(FormField::Rework(ReworkField::Send)),
        label: tr(SEND_REWORK),
        style: button_style,
    };
    let overflow = if need > 0 {
        draw_problem(frame, view, Modal::ReworkForm, &problem, chunks[2])
    } else {
        false
    };
    draw_button(frame, view, button, chunks[3]);
    last > 0 || overflow
}

pub(super) fn prompt_title(form: &PromptForm) -> String {
    format!("{} {}", tr("Prompt"), form.item_key)
}

pub(super) fn draw_prompt_form(
    frame: &mut Frame,
    view: &BoardView,
    form: &PromptForm,
    asks: bool,
    area: Rect,
) -> bool {
    let title = prompt_title(form);
    draw_text_form(
        frame,
        view,
        TextForm {
            modal: Modal::PromptForm,
            width: 70,
            title: &title,
            label: tr("Message:"),
            text: &form.text,
            asks,
        },
        area,
    )
}

pub(super) fn draw_rename_form(
    frame: &mut Frame,
    view: &BoardView,
    form: &RenameForm,
    asks: bool,
    area: Rect,
) -> bool {
    let width = 60.min(area.width);
    let problem = problem_lines(view, Modal::RenameForm, width.saturating_sub(2));
    let problem_count = u16::try_from(problem.len()).unwrap_or(u16::MAX);
    let height = area.height.min(4u16.saturating_add(problem_count));
    let popup = centered_rect_fixed(width, height, area);
    clear_popup(frame, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {} ", tr("Rename board")))
        .title_bottom(discard_question(asks));

    if problem.is_empty() {
        let text = Paragraph::new(vec![
            Line::from(tr("Board name:")),
            Line::from(format!("{}_", form.text)),
        ])
        .block(block);
        frame.render_widget(text, popup);
        return false;
    }
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    let need = problem_rows(&problem, inner.height, 2);
    if need > 0 {
        let [label_area, text_area, problem_area] = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Min(1),
                Constraint::Length(need),
            ])
            .areas(inner);
        frame.render_widget(Paragraph::new(tr("Board name:")), label_area);
        frame.render_widget(Paragraph::new(format!("{}_", form.text)), text_area);
        return draw_problem(frame, view, Modal::RenameForm, &problem, problem_area);
    }
    let text = Paragraph::new(vec![
        Line::from(tr("Board name:")),
        Line::from(format!("{}_", form.text)),
    ]);
    frame.render_widget(text, inner);
    false
}

pub(super) fn draw_sprint_form(
    frame: &mut Frame,
    view: &BoardView,
    form: &SprintForm,
    asks: bool,
    area: Rect,
) -> bool {
    let (title, button) = match form.mode {
        SprintMode::StartNow => (tr("Start sprint"), tr("[ Start sprint ]")),
        SprintMode::PlanOnly => (tr("Plan sprint"), tr("[ Schedule sprint ]")),
    };
    let width = 70.min(area.width);
    let problem = problem_lines(view, Modal::SprintForm, width.saturating_sub(2));
    let problem_count = u16::try_from(problem.len()).unwrap_or(u16::MAX);
    let height = 8u16.saturating_add(problem_count).min(area.height);
    let popup = centered_rect_fixed(width, height, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {title} "))
        .title_bottom(discard_question(asks));
    let inner = block.inner(popup);
    clear_popup(frame, popup);
    frame.render_widget(block, popup);

    let mode = match form.mode {
        SprintMode::StartNow => tr("◀ start now ▶"),
        SprintMode::PlanOnly => tr("◀ plan only ▶"),
    };
    let rows = vec![
        form_row(
            "Days",
            active_text(form.field == SprintField::Days, &form.days),
            form.field == SprintField::Days,
        ),
        form_row(
            "Goal",
            active_text(form.field == SprintField::Goal, &form.goal),
            form.field == SprintField::Goal,
        ),
        form_row("Mode", mode.to_string(), form.field == SprintField::Mode),
    ];
    let fields = [SprintField::Days, SprintField::Goal, SprintField::Mode].map(FormField::Sprint);
    let focused = (form.field != SprintField::Start).then_some(FormField::Sprint(form.field));

    let button_style = if form.field == SprintField::Start {
        active_style()
    } else {
        Style::default().fg(gray())
    };
    let button = Button {
        target: Target::Field(FormField::Sprint(SprintField::Start)),
        label: button,
        style: button_style,
    };
    let need = problem_rows(&problem, inner.height, 1 + 2);
    if need > 0 {
        let [fields_area, problem_area, button_area] = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Min(2),
                Constraint::Length(need),
                Constraint::Length(1),
            ])
            .areas(inner);
        draw_fields(frame, view, &fields, focused, rows, 10, fields_area);
        let overflow = draw_problem(frame, view, Modal::SprintForm, &problem, problem_area);
        draw_button(frame, view, button, button_area);
        return overflow;
    }
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(0), Constraint::Length(1)])
        .split(inner);
    draw_fields(frame, view, &fields, focused, rows, 10, chunks[0]);
    draw_button(frame, view, button, chunks[1]);
    false
}

pub(super) fn draw_sprint_edit_form(
    frame: &mut Frame,
    view: &BoardView,
    form: &SprintEditForm,
    asks: bool,
    area: Rect,
) -> bool {
    let width = 76.min(area.width);
    let problem = problem_lines(view, Modal::SprintEditForm, width.saturating_sub(2));
    let problem_count = u16::try_from(problem.len()).unwrap_or(u16::MAX);
    let height = 8u16.saturating_add(problem_count).min(area.height);
    let popup = centered_rect_fixed(width, height, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {} ", tr("Edit sprint")))
        .title_bottom(discard_question(asks));
    let inner = block.inner(popup);
    clear_popup(frame, popup);
    frame.render_widget(block, popup);

    let rows = vec![
        form_row(
            "Name",
            active_text(form.field == SprintEditField::Name, &form.name),
            form.field == SprintEditField::Name,
        ),
        form_row(
            "Days",
            active_text(form.field == SprintEditField::Days, &form.days),
            form.field == SprintEditField::Days,
        ),
        form_row(
            "Goal",
            active_text(form.field == SprintEditField::Goal, &form.goal),
            form.field == SprintEditField::Goal,
        ),
    ];
    let fields = [
        SprintEditField::Name,
        SprintEditField::Days,
        SprintEditField::Goal,
    ]
    .map(FormField::SprintEdit);
    let focused =
        (form.field != SprintEditField::Save).then_some(FormField::SprintEdit(form.field));

    let button_style = if form.field == SprintEditField::Save {
        active_style()
    } else {
        Style::default().fg(gray())
    };
    let button = Button {
        target: Target::Field(FormField::SprintEdit(SprintEditField::Save)),
        label: tr("[ Save sprint ]"),
        style: button_style,
    };
    let need = problem_rows(&problem, inner.height, 1 + 2);
    if need > 0 {
        let [fields_area, problem_area, button_area] = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Min(2),
                Constraint::Length(need),
                Constraint::Length(1),
            ])
            .areas(inner);
        draw_fields(frame, view, &fields, focused, rows, 10, fields_area);
        let overflow = draw_problem(frame, view, Modal::SprintEditForm, &problem, problem_area);
        draw_button(frame, view, button, button_area);
        return overflow;
    }
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(0), Constraint::Length(1)])
        .split(inner);
    draw_fields(frame, view, &fields, focused, rows, 10, chunks[0]);
    draw_button(frame, view, button, chunks[1]);
    false
}

#[cfg(test)]
pub(super) mod tests {
    use std::time::{Duration, Instant};

    use crossterm::event::{KeyCode, KeyModifiers, MouseEventKind};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::layout::Rect;

    use crate::domain::machine_choice::Lack;
    use crate::domain::{Difficulty, ItemKind};
    use crate::service::Recipient;

    use crate::tui::app::test_support::{click_on, test_app, turn_wheel};
    use crate::tui::app::{
        App, BoardView, Dropdown, DropdownTarget, LinkForm, Modal, NewItemField, NewItemForm,
        NoteAction, NoteForm, PlannedStart, PromptForm, RenameForm, ReworkForm, SprintEditField,
        SprintEditForm, SprintField, SprintForm, SprintMode, StartField, StartForm, StartMode,
        Target,
    };
    use crate::tui::ui::draw;
    use crate::tui::ui::i18n::{Locale, TEST_LOCALE};
    use crate::tui::ui::test_support::*;

    #[test]
    fn renders_new_item_modal_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.new_item = Some(NewItemForm {
            title: "new item".to_string(),
            field: NewItemField::Title,
            ..NewItemForm::default()
        });

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
    }

    #[test]
    fn renders_start_form_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.start_form = Some(StartForm {
            item_keys: vec!["S-1".to_string()],
            agent_kind: "claude".to_string(),
            fallback: None,
            dry_run: true,
            field: StartField::DryRun,
            mode: StartMode::Start,
            plan: Vec::new(),
        });

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
    }

    #[test]
    fn the_start_form_says_what_starts_now_and_what_waits() {
        const WIDTH: u16 = 80;
        let screen = |plan: Vec<PlannedStart>, height| {
            let backend = TestBackend::new(WIDTH, height);
            let mut terminal = Terminal::new(backend).expect("terminal");
            let mut view = sample_view();
            view.start_form = Some(StartForm {
                item_keys: plan.iter().map(|planned| planned.key.clone()).collect(),
                agent_kind: "claude".to_string(),
                fallback: None,
                dry_run: false,
                field: StartField::Start,
                mode: StartMode::Start,
                plan,
            });
            terminal.draw(|frame| draw(frame, &view)).expect("draw");
            let cells = terminal.backend().buffer().content();
            let rows = cells.chunks(usize::from(WIDTH));
            rows.map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
                .collect::<Vec<_>>()
        };
        let mixed = screen(
            vec![
                planned("S-1", starting(1)),
                planned("S-12", queued_start(2, &["S-1", "S-3"], 0)),
                planned("S-4", queued_start(3, &[], 1)),
            ],
            40,
        );
        let at = mixed
            .iter()
            .position(|row| row.contains("S-1   starts now"));
        let at = at.unwrap_or_else(|| panic!("{mixed:#?}"));
        assert!(
            mixed[at + 1].contains("S-12  waits for S-1, S-3"),
            "{mixed:#?}"
        );
        let last = "S-4   waits until In Progress has room, 1 ahead";
        assert!(mixed[at + 2].contains(last), "{mixed:#?}");
        assert!(mixed.concat().contains("[ Start ]"), "{mixed:#?}");

        // A single item that just starts needs no explanation.
        let single = screen(vec![planned("S-1", starting(1))], 40).concat();
        assert!(!single.contains("starts now"), "{single}");
        assert!(single.contains("[ Start ]"), "{single}");

        let waits = screen(vec![planned("S-1", queued_start(1, &["S-2"], 0))], 40).concat();
        assert!(waits.contains("waits for S-2"), "{waits}");
        assert!(waits.contains("[ Queue ]"), "{waits}");

        // Each says for which Machine it is, and why it does not start there now.
        let there = |is_online, id, waits_for: &[&str], ahead| {
            queued_on("mini", is_online, queued_start(id, waits_for, ahead))
        };
        let elsewhere = screen(
            vec![
                planned("S-1", queued_on("mini", true, starting(1))),
                planned("S-2", there(true, 2, &[], 1)),
                planned("S-3", there(false, 3, &["S-1"], 0)),
                planned("S-4", queued_on("air", false, queued_start(4, &[], 0))),
            ],
            40,
        );
        for says in [
            "S-1  starts now on mini",
            "S-2  waits until mini has room, 1 ahead",
            "S-3  for mini, waits for S-1",
            "S-4  waits until air is online",
        ] {
            assert!(
                elsewhere.iter().any(|row| row.contains(says)),
                "{elsewhere:#?}"
            );
        }

        // The queue chooses for these, also if it starts one here.
        let chosen = screen(
            vec![
                planned("S-1", queued_anywhere("mac", starting(1))),
                planned(
                    "S-2",
                    queued_anywhere("air", queued_on("air", true, starting(2))),
                ),
                planned("S-3", queued_anywhere("air", queued_start(3, &["S-1"], 0))),
                planned("S-4", queued_without(Lack::Room, queued_start(4, &[], 12))),
                kept("S-5", queued_without(Lack::Online, queued_start(5, &[], 0))),
            ],
            40,
        );
        for says in [
            "S-1  starts now · mac, chosen by the queue",
            "S-2  starts now on air · chosen by the queue",
            "S-3  waits for S-1 · chosen by the queue, now air",
            "S-4  waits until a machine has room, 12 ahead · chosen by the queue ",
            "S-5  already queued · waits until a machine is online · chosen by t",
        ] {
            assert!(chosen.iter().any(|row| row.contains(says)), "{chosen:#?}");
        }
        let single = vec![planned("S-1", queued_anywhere("mac", starting(1)))];
        let single = screen(single, 40).concat();
        assert!(single.contains("mac, chosen by the queue"), "{single}");

        // More than fit leave the form usable.
        let many = (1..=30).map(|id| planned(&format!("S-{id}"), queued_start(id, &["S-99"], 0)));
        let many = screen(many.collect(), 24).concat();
        assert!(many.contains("more"), "{many}");
        assert!(many.contains("[ Queue ]"), "{many}");

        // The title and the button are about what is not in the queue yet.
        let queued_before = [
            kept("S-5", starting(5)),
            kept("S-6", queued_start(6, &["S-9"], 0)),
        ];
        let with_queued = |new: &[PlannedStart]| {
            let screen = screen([new, &queued_before].concat(), 40);
            for shown in [
                "S-5  starting already",
                "S-6  already queued · waits for S-9",
            ] {
                assert!(screen.iter().any(|row| row.contains(shown)), "{screen:#?}");
            }
            screen.concat()
        };
        let one = with_queued(&[planned("S-1", starting(1))]);
        assert!(one.contains(" Start S-1 "), "{one}");
        assert!(one.contains("S-1  starts now"), "{one}");
        assert!(one.contains("[ Start ]"), "{one}");
        let two = with_queued(&[
            planned("S-1", queued_start(1, &["S-9"], 0)),
            planned("S-2", queued_start(2, &["S-9"], 0)),
        ]);
        assert!(two.contains("Start 2 marked item(s): S-1, S-2 "), "{two}");
        assert!(two.contains("[ Queue ]"), "{two}");
    }

    #[test]
    fn renders_note_form_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.note_form = Some(NoteForm {
            item_key: "S-1".to_string(),
            action: NoteAction::Block,
            text: "waiting on API key".to_string(),
        });

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
    }

    #[test]
    fn renders_prompt_form_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.prompt_form = Some(PromptForm::new(
            "S-1".to_string(),
            "please add tests".to_string(),
        ));

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");

        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(contents.contains("Prompt S-1"), "contents: {contents}");
        assert!(
            contents.contains("please add tests"),
            "contents: {contents}"
        );
    }

    #[test]
    fn forms_for_one_text_show_its_lines_and_grow_up_to_the_screen() {
        let prompt = |text: &str| {
            let mut view = sample_view();
            view.prompt_form = Some(PromptForm::new("S-1".to_string(), text.to_string()));
            view
        };
        let note = |text: &str| {
            let mut view = sample_view();
            view.note_form = Some(NoteForm {
                item_key: "S-1".to_string(),
                action: NoteAction::Block,
                text: text.to_string(),
            });
            view
        };
        // The rows inside the frame of the form.
        let rows = |view: &BoardView| -> Vec<String> {
            let cells = screen_cells(100, 24, |frame| draw(frame, view));
            let rows: Vec<String> = cells.iter().map(|row| row.concat()).collect();
            let top = rows.iter().position(|row| row.contains("S-1 ─")).unwrap();
            let left = rows[top].chars().position(|it| it == '╭').unwrap() + 1;
            let inside = |row: &String| {
                let text = row.chars().skip(left).take_while(|it| *it != '│');
                text.collect::<String>().trim_end().to_string()
            };
            let rows = rows[top + 1..].iter();
            rows.take_while(|row| row.chars().nth(left - 1) != Some('╰'))
                .map(inside)
                .collect()
        };

        assert_eq!(
            rows(&prompt("first\n\tsecond")),
            ["Message:", "first", "    second_"]
        );
        assert_eq!(
            rows(&note("first\nsecond\n")),
            ["Reason:", "first", "second", "_"]
        );
        // A line that is too long for the form goes on in the next row.
        let long = rows(&note(&"word ".repeat(30)));
        assert_eq!(long.concat().matches("word").count(), 30, "{long:?}");

        let lines: Vec<String> = (1..=60).map(|number| format!("line {number}.")).collect();
        for view in [prompt(&lines.join("\n")), note(&lines.join("\n"))] {
            let rows = rows(&view);
            assert_eq!(rows.len(), 17, "{rows:?}");
            assert_eq!(rows.last().unwrap(), "line 60._");
        }
    }

    #[test]
    fn the_rework_form_shows_the_recipient_and_follows_the_typing() {
        let lines: Vec<String> = (1..=60).map(|number| format!("point {number}.")).collect();
        let mut view = sample_view();
        view.rework_form = Some(ReworkForm::new(
            "S-1".to_string(),
            String::new(),
            lines.join("\n"),
            Recipient::Linked("scrum-demo-s-1".to_string()),
        ));
        let screen = |view: &BoardView| -> String {
            let mut terminal = Terminal::new(TestBackend::new(120, 30)).expect("terminal");
            terminal.draw(|frame| draw(frame, view)).expect("draw");
            let cells = terminal.backend().buffer().content();
            cells.iter().map(|cell| cell.symbol()).collect()
        };

        let start = screen(&view);
        for text in [
            "Rework S-1",
            "To: scrum-demo-s-1 (still running)",
            "point 1.",
            "[ Return for rework ]",
        ] {
            assert!(start.contains(text), "{text}: {start}");
        }
        assert!(!start.contains("point 60."), "{start}");

        let form = view.rework_form.as_mut().unwrap();
        form.input_char('!');
        let end = screen(&view);
        assert!(end.contains("point 60.!_"), "{end}");
        assert!(!end.contains("point 1."), "{end}");

        // Drawing brought the offset back into range, so one step is visible.
        view.rework_form.as_ref().unwrap().scroll_by(-1);
        assert!(!screen(&view).contains("point 60.!_"));

        let form = view.rework_form.as_mut().unwrap();
        form.text.clear();
        form.recipient = Recipient::New;
        let empty = screen(&view);
        assert!(empty.contains("To: a new agent"), "{empty}");
        assert!(empty.contains("type the reason"), "{empty}");

        let form = view.rework_form.as_mut().unwrap();
        form.recipient = Recipient::Replaced("claude".to_string());
        let replaced = screen(&view);
        assert!(
            replaced
                .contains("To: a new agent, with all earlier reasons (claude is another agent)"),
            "{replaced}"
        );
    }

    #[test]
    fn renders_rename_form_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.rename_form = Some(RenameForm::new("我的新项目"));

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");

        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(contents.contains("Rename board"));
        // Wide CJK glyphs leave an empty cell after each character, so
        // compare the whitespace-stripped buffer.
        let compact: String = contents.split_whitespace().collect();
        assert!(compact.contains("我的新项目"));
    }

    #[test]
    fn renders_link_form_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.link_form = Some(LinkForm::new("S-1".to_string(), Default::default()));

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
    }

    #[test]
    fn renders_dropdown_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.new_item = Some(NewItemForm::default());
        view.dropdown = Some(Dropdown {
            target: DropdownTarget::NewItem(NewItemField::Kind),
            title: "Kind",
            options: ItemKind::ALL.map(|kind| kind.label().to_string()).into(),
            selected: 1,
            current: 1,
        });

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");
    }

    #[test]
    fn the_form_and_its_list_have_the_marks_of_the_difficulties() {
        for (locale, names) in [
            (Locale::En, ["not set", "▽ easy", "◐ medium", "▲ hard"]),
            (Locale::Zh, ["未标明", "▽ 简单", "◐ 中等", "▲ 困难"]),
        ] {
            TEST_LOCALE.set(Some(locale));
            let mut view = sample_view();
            let shown = |view: &BoardView| {
                let cells = screen_cells(120, 40, |frame| draw(frame, view));
                cells.concat().concat()
            };
            let difficulties = [None].into_iter().chain(Difficulty::ALL.map(Some));
            for (difficulty, name) in difficulties.zip(names) {
                let form = NewItemForm {
                    field: NewItemField::Difficulty,
                    difficulty,
                    ..NewItemForm::default()
                };
                view.dropdown = None;
                view.new_item = Some(form.clone());
                let text = format!("{name} ▾");
                let screen = shown(&view);
                assert!(screen.contains(&text), "{text}: {screen}");

                view.dropdown = form.dropdown();
                let screen = shown(&view);
                for choice in names {
                    assert!(screen.contains(choice), "{choice}: {screen}");
                }
                assert!(screen.contains(&format!("▸ {name}  ✓")), "{name}: {screen}");
            }
        }
    }

    #[test]
    fn renders_agent_dropdown_and_marks_the_current_value() {
        let backend = TestBackend::new(80, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.start_form = Some(StartForm {
            item_keys: vec!["S-1".to_string()],
            agent_kind: "claude".to_string(),
            fallback: None,
            dry_run: false,
            field: StartField::Agent,
            mode: StartMode::Start,
            plan: Vec::new(),
        });
        // The form holds `claude` while the cursor sits on another kind, so
        // the current value needs its own marker.
        let options: Vec<String> = crate::herdr::AGENT_KINDS
            .iter()
            .map(|kind| (*kind).to_string())
            .collect();
        let current = options.iter().position(|kind| kind == "claude").unwrap();
        let selected = options.len() - 1;
        view.dropdown = Some(Dropdown {
            target: DropdownTarget::AgentKind,
            title: "Agent",
            options,
            selected,
            current,
        });

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");

        let rendered: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(rendered.contains("muse"), "rendered: {rendered}");
        assert!(rendered.contains("claude  ✓"), "rendered: {rendered}");
        assert!(rendered.contains("▸ muse"), "rendered: {rendered}");
    }

    #[test]
    fn renders_sprint_form_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.sprint_form = Some(SprintForm {
            goal: "ship the sprint".to_string(),
            field: SprintField::Goal,
            ..SprintForm::new(14, SprintMode::StartNow)
        });

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");

        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(contents.contains("Start sprint"));
        assert!(contents.contains("start now"));
    }

    #[test]
    fn renders_planned_sprint_form_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.sprint_form = Some(SprintForm {
            goal: "next time".to_string(),
            field: SprintField::Mode,
            ..SprintForm::new(14, SprintMode::PlanOnly)
        });

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");

        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(contents.contains("Plan sprint"));
        assert!(contents.contains("plan only"));
    }

    #[test]
    fn renders_sprint_edit_form_without_panicking() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut view = sample_view();
        view.sprint_edit_form = Some(SprintEditForm {
            field: SprintEditField::Save,
            ..SprintEditForm::new(&burndown_sprint())
        });

        terminal
            .draw(|frame| draw(frame, &view))
            .expect("draw should succeed");

        let contents: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(contents.contains("Edit sprint"));
        assert!(contents.contains("Save sprint"));
    }
    /// A form that holds no more than its fields must still be there in a narrow window:
    /// it shows what the keys are for and the button that confirms it.
    #[test]
    fn the_start_form_for_one_item_fits_in_a_narrow_window() {
        TEST_LOCALE.set(Some(Locale::En));
        let mut view = sample_view();
        view.start_form = Some(StartForm {
            item_keys: vec!["S-1".to_string()],
            agent_kind: "claude".to_string(),
            fallback: None,
            dry_run: false,
            field: StartField::Agent,
            mode: StartMode::Start,
            plan: vec![planned("S-1", starting(1))],
        });
        for width in [40, 50, 80] {
            let cells = screen_cells(width, 12, |frame| draw(frame, &view));
            let shown: String = cells
                .iter()
                .map(|row| row.concat())
                .collect::<Vec<_>>()
                .join("\n");
            for text in ["Start S-1", "claude", "Dry run", "[ Start ]"] {
                assert!(
                    shown.contains(text),
                    "{width} columns: {text} missing:\n{shown}"
                );
            }
            assert!(
                cells.iter().any(|row| row.concat().contains('╭')),
                "{width} columns: the form has no frame"
            );
        }
        TEST_LOCALE.set(None);
    }
    #[test]
    fn the_link_form_fits_in_a_narrow_window() {
        TEST_LOCALE.set(Some(Locale::En));
        let mut view = sample_view();
        let mut form = LinkForm::new("S-1".to_string(), [None, None, None, None]);
        form.workspace = "w1_".to_string();
        form.tab = "w1:t2".to_string();
        form.pane = "w1:p1".to_string();
        form.agent = "claude".to_string();
        view.link_form = Some(form);
        for width in [40, 50, 80] {
            let cells = screen_cells(width, 12, |frame| draw(frame, &view));
            let shown: String = cells
                .iter()
                .map(|row| row.concat())
                .collect::<Vec<_>>()
                .join("\n");
            for text in ["Link S-1", "w1_", "w1:t2", "w1:p1", "claude", "[ Link ]"] {
                assert!(
                    shown.contains(text),
                    "{width} columns: {text} missing:\n{shown}"
                );
            }
        }
        TEST_LOCALE.set(None);
    }
    #[test]
    fn a_preview_is_cut_by_columns_not_by_characters() {
        TEST_LOCALE.set(Some(Locale::En));
        let long = "重试".repeat(20);
        let preview = super::long_preview(&long);
        assert!(preview.ends_with('…'), "{preview}");
        let width = ratatui::text::Span::raw(preview.as_str()).width();
        assert!(width <= 46, "{width}: {preview}");

        let short = "重试一次失败后显示原因";
        assert_eq!(super::long_preview(short), short);

        let ascii = "a".repeat(46);
        assert_eq!(super::long_preview(&ascii), ascii);
        assert!(super::long_preview(&"a".repeat(47)).ends_with('…'));

        let multi = format!("{long}\nsecond");
        assert!(super::long_preview(&multi).ends_with("(2 lines)"));
        TEST_LOCALE.set(None);
    }

    fn new_item_label(field: NewItemField) -> &'static str {
        match field {
            NewItemField::Title => "Title",
            NewItemField::Kind => "Kind",
            NewItemField::Priority => "Priority",
            NewItemField::Sprint => "Sprint",
            NewItemField::Points => "Points",
            NewItemField::Difficulty => "Difficulty",
            NewItemField::Labels => "Labels",
            NewItemField::Description => "Description",
            NewItemField::Acceptance => "Acceptance",
            NewItemField::Create => "[ Create item ]",
        }
    }

    /// Where `needle` starts on a screen, as a cell.
    pub(in crate::tui::ui) fn place(cells: &[Vec<String>], needle: &str) -> Option<(u16, u16)> {
        cells.iter().enumerate().find_map(|(y, row)| {
            // The second cell of a wide character is empty.
            let mut begins = (0..row.len()).filter(|&x| !row[x].is_empty());
            let x = begins.find(|&x| row[x..].concat().starts_with(needle))?;
            Some((x as u16, y as u16))
        })
    }

    pub(in crate::tui::ui) fn at(cells: &[Vec<String>], needle: &str) -> (u16, u16) {
        place(cells, needle)
            .unwrap_or_else(|| panic!("no {needle} on screen:\n{}", screen_text(cells)))
    }

    pub(in crate::tui::ui) fn screen_text(cells: &[Vec<String>]) -> String {
        let rows: Vec<String> = cells.iter().map(|row| row.concat()).collect();
        rows.join("\n")
    }

    pub(in crate::tui::ui) fn show(app: &App, width: u16, height: u16) -> Vec<Vec<String>> {
        screen_cells(width, height, |frame| draw(frame, &app.view))
    }

    pub(in crate::tui::ui) fn screen(width: u16, height: u16) -> Rect {
        Rect::new(0, 0, width, height)
    }

    /// One tap, a second after the last one.
    pub(in crate::tui::ui) fn tap(app: &mut App, screen: Rect, at: (u16, u16), now: &mut Instant) {
        *now += Duration::from_secs(1);
        click_on(app, screen, at, *now);
    }

    /// Where the hint that does `what` is in the list behind `⋯`, if that is open.
    pub(in crate::tui::ui) fn line_of_more(
        app: &App,
        screen: Rect,
        what: &str,
    ) -> Option<(u16, u16)> {
        let cells = show(app, screen.width, screen.height);
        let targets = app.view.targets.borrow();
        let mut rows = screen.rows().filter(|row| {
            let mut targets = row.positions().filter_map(|at| targets.at(at.x, at.y));
            let is_line = targets.any(|target| matches!(target, Target::Entry(_)));
            is_line
                && cells[usize::from(row.y)]
                    .concat()
                    .contains(&format!("  {what} "))
        });
        let y = rows.next()?.y;
        let (x, _) = at(&cells[usize::from(y)..], what);
        Some((x, y))
    }

    /// Tap on the hint that does `what`: in the last line, or behind `⋯` if that has no room for
    /// it.
    pub(in crate::tui::ui) fn tap_hint(app: &mut App, screen: Rect, what: &str, now: &mut Instant) {
        let last = screen.height - 1;
        let cells = show(app, screen.width, screen.height);
        let footer = &cells[usize::from(last)..];
        if let Some((x, _)) = place(footer, &format!(" {what}")) {
            return tap(app, screen, (x + 1, last), now);
        }
        let (x, _) = at(footer, "⋯");
        tap(app, screen, (x, last), now);
        let line = line_of_more(app, screen, what);
        let line = line.unwrap_or_else(|| panic!("no {what} behind ⋯:\n{}", screen_text(&cells)));
        tap(app, screen, line, now);
    }

    /// Whether [`tap_hint`] finds it.
    pub(in crate::tui::ui) fn has_hint(app: &mut App, screen: Rect, what: &str) -> bool {
        let cells = show(app, screen.width, screen.height);
        let footer = &cells[usize::from(screen.height) - 1..];
        if place(footer, &format!(" {what}")).is_some() || place(footer, "⋯").is_none() {
            return place(footer, &format!(" {what}")).is_some();
        }
        app.view.more = Some(app.view.new_more());
        let is_listed = line_of_more(app, screen, what).is_some();
        app.view.more = None;
        is_listed
    }

    /// Two taps close enough in time and place to be a double tap.
    pub(in crate::tui::ui) fn double_tap(
        app: &mut App,
        screen: Rect,
        at: (u16, u16),
        now: &mut Instant,
    ) {
        *now += Duration::from_secs(1);
        click_on(app, screen, at, *now);
        *now += Duration::from_millis(100);
        click_on(app, screen, at, *now);
    }

    pub(in crate::tui::ui) fn type_text(app: &mut App, text: &str) {
        for character in text.chars() {
            app.handle_key(KeyCode::Char(character), KeyModifiers::NONE);
        }
    }

    /// Scroll down with the wheel until `needle` is on the screen.
    pub(in crate::tui::ui) fn scroll_to(
        app: &mut App,
        width: u16,
        height: u16,
        needle: &str,
        now: &mut Instant,
    ) {
        for _ in 0..20 {
            let cells = show(app, width, height);
            if place(&cells, needle).is_some() {
                return;
            }
            *now += Duration::from_secs(1);
            assert!(
                turn_wheel(app, MouseEventKind::ScrollDown, (2, 2), *now),
                "{needle} never came into sight:\n{}",
                screen_text(&cells)
            );
        }
        panic!("{needle} never came into sight");
    }

    /// Open the list of the field called `title` with a double tap, and choose its entry at `index`
    /// with another one.
    pub(in crate::tui::ui) fn choose(
        app: &mut App,
        width: u16,
        height: u16,
        title: &str,
        index: u16,
        now: &mut Instant,
    ) {
        let area = screen(width, height);
        let cells = show(app, width, height);
        double_tap(app, area, at(&cells, title), now);
        let cells = show(app, width, height);
        let needle = format!("╭ {title} ");
        let (top, left) = cells
            .iter()
            .enumerate()
            .find_map(|(y, row)| {
                let x = row.iter().position(|cell| cell == "╭")?;
                row.concat()
                    .contains(&needle)
                    .then_some((y as u16, x as u16))
            })
            .unwrap_or_else(|| panic!("no list {title}:\n{}", screen_text(&cells)));
        double_tap(app, area, (left + 2, top + 1 + index), now);
    }

    #[test]
    fn forms_show_the_focused_field_and_the_buttons_in_short_windows() {
        TEST_LOCALE.set(Some(Locale::En));
        let labels = [
            NewItemField::Title,
            NewItemField::Kind,
            NewItemField::Priority,
            NewItemField::Sprint,
            NewItemField::Points,
            NewItemField::Difficulty,
            NewItemField::Labels,
            NewItemField::Description,
            NewItemField::Acceptance,
        ];
        for (width, height) in [(40, 8), (40, 12), (80, 9), (120, 12)] {
            let mut app = test_app();
            app.handle_key(KeyCode::Char('n'), KeyModifiers::NONE);
            for field in labels {
                assert_eq!(
                    app.view.new_item.as_ref().expect("the form").field,
                    field,
                    "{width}x{height}"
                );
                let cells = show(&app, width, height);
                let shown = screen_text(&cells);
                let label = new_item_label(field);
                assert!(
                    place(&cells, label).is_some(),
                    "{width}x{height}: the focused field {label} is not in sight:\n{shown}"
                );
                assert!(
                    place(&cells, "[ Create item ]").is_some(),
                    "{width}x{height}: the button is not in sight:\n{shown}"
                );
                app.handle_key(KeyCode::Tab, KeyModifiers::NONE);
            }
            // The button is a field of its own, and it is always there.
            assert_eq!(
                app.view.new_item.as_ref().expect("the form").field,
                NewItemField::Create
            );
            let cells = show(&app, width, height);
            assert!(
                place(&cells, "[ Create item ]").is_some(),
                "{width}x{height}"
            );
            app.handle_key(KeyCode::Tab, KeyModifiers::NONE);
            assert_eq!(
                app.view.new_item.as_ref().expect("the form").field,
                NewItemField::Title
            );
        }
        TEST_LOCALE.set(None);
    }

    #[test]
    fn the_other_forms_keep_their_fields_and_buttons_in_sight_in_short_windows() {
        TEST_LOCALE.set(Some(Locale::En));
        let cases: [(Modal, &[&str], &[&str]); 5] = [
            (Modal::StartForm, &["Agent", "Dry run"], &["[ Start ]"]),
            (
                Modal::LinkForm,
                &["Workspace", "Tab", "Pane", "Agent"],
                &["[ Link ]"],
            ),
            (
                Modal::SprintForm,
                &["Days", "Goal", "Mode"],
                &["[ Start sprint ]"],
            ),
            (
                Modal::SprintEditForm,
                &["Name", "Days", "Goal"],
                &["[ Save sprint ]"],
            ),
            (
                Modal::MachineForm,
                &["Alias", "Colour"],
                &["[ Save ]", "[ Cancel ]"],
            ),
        ];
        for (width, height) in [(40, 8), (80, 9)] {
            for (modal, labels, buttons) in cases {
                let mut app = test_app();
                app.view = super::super::modal_hints::tests::opened(modal);
                for label in labels {
                    let cells = show(&app, width, height);
                    let shown = screen_text(&cells);
                    assert!(
                        place(&cells, label).is_some(),
                        "{modal:?} {width}x{height}: {label} not in sight:\n{shown}"
                    );
                    for button in buttons {
                        assert!(
                            place(&cells, button).is_some(),
                            "{modal:?} {width}x{height}: {button} not in sight:\n{shown}"
                        );
                    }
                    app.handle_key(KeyCode::Tab, KeyModifiers::NONE);
                }
            }
        }
        TEST_LOCALE.set(None);
    }

    #[test]
    fn the_wheel_scrolls_a_short_form_and_keeps_the_focused_field_in_sight() {
        TEST_LOCALE.set(Some(Locale::En));
        for (width, height) in [(40, 8), (40, 12), (80, 9), (120, 12)] {
            let mut app = test_app();
            app.handle_key(KeyCode::Char('n'), KeyModifiers::NONE);
            let now = Instant::now();
            let wheel = |app: &mut App, kind, seconds: u64| {
                show(app, width, height);
                turn_wheel(app, kind, (2, 2), now + Duration::from_secs(seconds))
            };
            let mut visible_end = false;
            for step in 0..20 {
                let changed = wheel(&mut app, MouseEventKind::ScrollDown, step + 1);
                let cells = show(&app, width, height);
                let shown = screen_text(&cells);
                let focused = app.view.new_item.as_ref().expect("the form").field;
                let label = new_item_label(focused);
                assert!(
                    place(&cells, label).is_some(),
                    "{width}x{height}, step {step}: focused {label} not in sight:\n{shown}"
                );
                if place(&cells, "Acceptance").is_some() {
                    visible_end = true;
                    break;
                }
                assert!(
                    changed,
                    "{width}x{height}, step {step}: the wheel did not scroll:\n{shown}"
                );
            }
            assert!(
                visible_end,
                "{width}x{height}: Acceptance stayed out of sight"
            );

            // At the end it goes no further, and up again it returns to the start.
            let focused = app.view.new_item.as_ref().expect("the form").field;
            assert!(!wheel(&mut app, MouseEventKind::ScrollDown, 30));
            assert_eq!(app.view.new_item.as_ref().expect("the form").field, focused);
            let mut back = false;
            for step in 0..20 {
                let cells = show(&app, width, height);
                if place(&cells, "Title").is_some() {
                    back = true;
                    break;
                }
                assert!(
                    wheel(&mut app, MouseEventKind::ScrollUp, 40 + step),
                    "{width}x{height}, step {step}: the wheel did not go up"
                );
                let cells = show(&app, width, height);
                let focused = app.view.new_item.as_ref().expect("the form").field;
                let label = new_item_label(focused);
                assert!(
                    place(&cells, label).is_some(),
                    "{width}x{height}, step {step}: focused {label} not in sight"
                );
            }
            assert!(back, "{width}x{height}: Title did not come back");
        }

        // In a window high enough for all fields, the wheel does nothing.
        let mut app = test_app();
        app.handle_key(KeyCode::Char('n'), KeyModifiers::NONE);
        let before = show(&app, 120, 40);
        assert!(place(&before, "Acceptance").is_some());
        let now = Instant::now();
        assert!(!turn_wheel(
            &mut app,
            MouseEventKind::ScrollDown,
            (2, 2),
            now
        ));
        assert_eq!(
            app.view.new_item.as_ref().expect("the form").field,
            NewItemField::Title
        );
        TEST_LOCALE.set(None);
    }

    #[test]
    fn a_new_item_form_can_be_filled_and_submitted_with_taps_and_touches_alone() {
        use ItemKind::Bug;
        TEST_LOCALE.set(Some(Locale::En));
        for (width, height) in [(40, 12), (80, 9)] {
            let mut app = test_app();
            let area = screen(width, height);
            let now = &mut Instant::now();
            app.view.new_item = Some(NewItemForm::default());

            // Type into the fields of the form with the soft keyboard of the tablet.
            let cells = show(&app, width, height);
            tap(&mut app, area, at(&cells, "Title"), now);
            type_text(&mut app, "Touch item");

            for (field, title, index) in [
                (NewItemField::Kind, "Kind", 2),
                (NewItemField::Priority, "Priority", 0),
                (NewItemField::Sprint, "Sprint", 2),
            ] {
                scroll_to(&mut app, width, height, new_item_label(field), now);
                let cells = show(&app, width, height);
                tap(&mut app, area, at(&cells, new_item_label(field)), now);
                choose(&mut app, width, height, title, index, now);
            }

            scroll_to(&mut app, width, height, "Points", now);
            let cells = show(&app, width, height);
            tap(&mut app, area, at(&cells, "Points"), now);
            type_text(&mut app, "5");

            scroll_to(&mut app, width, height, "Difficulty", now);
            let cells = show(&app, width, height);
            tap(&mut app, area, at(&cells, "Difficulty"), now);
            choose(&mut app, width, height, "Difficulty", 3, now);

            scroll_to(&mut app, width, height, "Labels", now);
            let cells = show(&app, width, height);
            tap(&mut app, area, at(&cells, "Labels"), now);
            type_text(&mut app, "tui");

            scroll_to(&mut app, width, height, "Description", now);
            let cells = show(&app, width, height);
            tap(&mut app, area, at(&cells, "Description"), now);
            type_text(&mut app, "a gp to fill");
            app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
            type_text(&mut app, "in two lines");
            // A letter is missing in the first one.
            let cells = show(&app, width, height);
            tap(&mut app, area, at(&cells, "p to fill"), now);
            type_text(&mut app, "a");
            let cells = show(&app, width, height);
            tap(&mut app, area, at(&cells, "[ Done ]"), now);

            scroll_to(&mut app, width, height, "Acceptance", now);
            let cells = show(&app, width, height);
            tap(&mut app, area, at(&cells, "Acceptance"), now);
            type_text(&mut app, "accept");
            let cells = show(&app, width, height);
            tap(&mut app, area, at(&cells, "[ Done ]"), now);

            let form = app.view.new_item.as_ref().expect("the form");
            assert_eq!(form.title, "Touch item", "{width}x{height}");
            assert_eq!(form.kind, Bug, "{width}x{height}");
            assert_eq!(form.priority, 1, "{width}x{height}");
            assert_eq!(form.sprint.label(), "backlog", "{width}x{height}");
            assert_eq!(form.points, "5", "{width}x{height}");
            assert_eq!(form.difficulty, Some(Difficulty::Hard), "{width}x{height}");
            assert_eq!(form.labels, "tui", "{width}x{height}");
            let description = "a gap to fill\nin two lines";
            assert_eq!(form.description, description, "{width}x{height}");
            assert_eq!(form.acceptance, "accept", "{width}x{height}");

            // The button stayed in sight the whole way and submits the form.
            let cells = show(&app, width, height);
            double_tap(&mut app, area, at(&cells, "[ Create item ]"), now);
            assert!(
                app.view.new_item.is_none(),
                "{width}x{height}: the form is still open"
            );
            let item = app
                .store
                .get_item(app.board.id, "S-1")
                .expect("read")
                .expect("the new item");
            assert_eq!(item.title, "Touch item");
            assert_eq!(item.kind, Bug);
            assert_eq!(item.priority, 1);
            assert_eq!(item.sprint_id, None);
            assert_eq!(item.points, Some(5));
            assert_eq!(item.difficulty, Some(Difficulty::Hard));
            assert_eq!(item.labels, ["tui"]);
            assert_eq!(item.description.as_deref(), Some(description));
            assert_eq!(item.acceptance.as_deref(), Some("accept"));
        }
        TEST_LOCALE.set(None);
    }
}
