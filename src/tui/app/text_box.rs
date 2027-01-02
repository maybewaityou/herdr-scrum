//! The Text Box: an input of several lines over the form or other overlay that its text belongs to,
//! in which a finger and a keyboard can change the text at any place. Where the text goes is a
//! [`TextTarget`], so that the box knows nothing about the forms.

use std::cell::Cell;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyModifiers};
use ratatui::layout::{Position, Rect};
use unicode_segmentation::UnicodeSegmentation;

use super::forms::{ReworkField, TextEditRequest, TextTarget};
use super::input::Input;
use super::targets::{FormField, Target};
use super::view::{BoardView, Modal};
use super::{App, NewItemForm};
use crate::service::EditedText;
use crate::service::retro::RetroNotes;
use crate::tui::ui::{TextCursor, TextRows};

/// How often a text is saved at most while the human writes it.
const KEEP_INTERVAL: Duration = Duration::from_secs(1);

/// A text that is being written, with its cursor.
#[derive(Debug, Clone)]
pub struct TextBox {
    pub target: TextTarget,
    text: String,
    opened_with: String,
    cursor: TextCursor,
    /// The column that ↑ and ↓ stay in, also past rows that are shorter.
    column: Option<usize>,
    /// The first row on the screen.
    top: Cell<usize>,
    /// Where the last frame has shown the text.
    area: Cell<Rect>,
    /// Whether the draft of the form has the text as it is now.
    is_kept: bool,
}

impl TextBox {
    pub fn new(target: TextTarget, text: &str) -> Self {
        // An editor may have left something that no input takes.
        let text = cleaned(text);
        Self {
            target,
            cursor: TextCursor::at(text.len()),
            opened_with: text.clone(),
            text,
            column: None,
            top: Cell::default(),
            area: Cell::default(),
            is_kept: true,
        }
    }

    /// The notes of a Retrospective. There are headings in them, so the human does not begin at
    /// their end, but behind the first entry.
    fn of_notes(notes: &RetroNotes) -> Self {
        // Who taps behind an empty bullet only has to type.
        let text = notes.sections();
        let text = text.replace("\n-\n", "\n- \n");
        let text = text.replace("\n- [ ]\n", "\n- [ ] \n");
        let mut text_box = Self::new(TextTarget::Retro, &text);
        // Below a heading and a blank line.
        let lines = text_box.text.split_inclusive('\n').take(3);
        let end: usize = lines.map(str::len).sum();
        text_box.cursor = TextCursor::at(end.saturating_sub(1));
        text_box
    }

    pub(super) fn is_changed(&self) -> bool {
        self.text != self.opened_with
    }

    fn rows(&self) -> TextRows<'_> {
        TextRows::new(&self.text, self.area.get().width)
    }

    /// How many rows are on the screen.
    fn height(&self) -> usize {
        usize::from(self.area.get().height.max(1))
    }

    /// Have the text in this `area` of the screen. Returns the rows that are there and the place
    /// of the cursor, which is always in one of them.
    pub fn show_in(&self, area: Rect) -> (Vec<String>, Position) {
        self.area.set(area);
        let (rows, height) = (self.rows(), self.height());
        let (row, column) = rows.place_of(self.cursor);
        let lowest = row.min(rows.count().saturating_sub(height));
        let top = self.top.get().clamp((row + 1).saturating_sub(height), row);
        let top = top.min(lowest);
        self.top.set(top);
        let shown = (top..rows.count()).take(usize::from(area.height));
        let shown = shown.map(|row| rows.shown(row)).collect();
        let to_u16 = |cells: usize| u16::try_from(cells).unwrap_or(u16::MAX);
        let at = Position {
            x: area.x.saturating_add(to_u16(column)),
            y: area.y.saturating_add(to_u16(row - top)),
        };
        (shown, at)
    }

    #[cfg(test)]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// How many rows are above the first one on the screen.
    #[cfg(test)]
    pub fn top(&self) -> u16 {
        self.top.get() as u16
    }

    fn go_to(&mut self, cursor: TextCursor) {
        self.cursor = cursor;
        self.column = None;
    }

    /// Put the cursor where a click was. Below the text, that is its end.
    pub(super) fn click(&mut self, at: Position) {
        let area = self.area.get();
        let rows = self.rows();
        let row = self.top.get() + usize::from(at.y.saturating_sub(area.y));
        let column = usize::from(at.x.saturating_sub(area.x));
        let cursor = if row < rows.count() {
            rows.at(row, column)
        } else {
            TextCursor::at(self.text.len())
        };
        self.go_to(cursor);
    }

    /// Scroll by so many rows. As the field with the keys in a form, the cursor stays on the
    /// screen. Returns whether anything has moved.
    pub(super) fn scroll(&mut self, step: i8) -> bool {
        let (rows, height) = (self.rows(), self.height());
        let last_top = rows.count().saturating_sub(height);
        let before = self.top.get().min(last_top);
        let top = before.saturating_add_signed(step.into()).min(last_top);
        if top == before {
            return false;
        }
        let (row, column) = rows.place_of(self.cursor);
        let near = row.clamp(top, top + height - 1);
        if near != row {
            let column = self.column.unwrap_or(column);
            let cursor = rows.at(near, column);
            (self.cursor, self.column) = (cursor, Some(column));
        }
        self.top.set(top);
        true
    }

    /// Put a text at the cursor, which is behind it then.
    fn insert(&mut self, text: &str) {
        self.text.insert_str(self.cursor.at, text);
        self.go_to(TextCursor::at(self.cursor.at + text.len()));
        self.is_kept = false;
    }

    pub fn paste(&mut self, pasted: &str) {
        self.insert(&cleaned(pasted));
    }

    fn remove(&mut self, from: usize, to: usize) {
        if from < to {
            self.text.replace_range(from..to, "");
            self.is_kept = false;
        }
        self.go_to(TextCursor::at(from));
    }

    /// Where the character before the cursor begins. An emoji can consist of several.
    fn before(&self) -> usize {
        let mut before = self.text[..self.cursor.at].grapheme_indices(true);
        before.next_back().map_or(0, |(at, _)| at)
    }

    /// Where the character behind the cursor ends.
    fn behind(&self) -> usize {
        let mut behind = self.text[self.cursor.at..].graphemes(true);
        self.cursor.at + behind.next().map_or(0, str::len)
    }

    fn go_down(&mut self, by: isize) {
        let rows = self.rows();
        let (row, column) = rows.place_of(self.cursor);
        let column = self.column.unwrap_or(column);
        let row = row.saturating_add_signed(by).min(rows.count() - 1);
        let cursor = rows.at(row, column);
        (self.cursor, self.column) = (cursor, Some(column));
    }

    /// What a key does to the text.
    fn press(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        // One row stays, so that the human sees where it goes on.
        let page = self.height().saturating_sub(1).max(1) as isize;
        match code {
            KeyCode::Char(character)
                if !modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.insert(character.encode_utf8(&mut [0; 4]));
            }
            KeyCode::Enter => self.insert("\n"),
            KeyCode::Backspace => self.remove(self.before(), self.cursor.at),
            KeyCode::Delete => self.remove(self.cursor.at, self.behind()),
            KeyCode::Left => self.go_to(TextCursor::at(self.before())),
            KeyCode::Right => self.go_to(TextCursor::at(self.behind())),
            KeyCode::Up => self.go_down(-1),
            KeyCode::Down => self.go_down(1),
            KeyCode::PageUp => self.go_down(-page),
            KeyCode::PageDown => self.go_down(page),
            KeyCode::Home | KeyCode::End => {
                let rows = self.rows();
                let (row, _) = rows.place_of(self.cursor);
                let column = if code == KeyCode::Home { 0 } else { usize::MAX };
                let cursor = rows.at(row, column);
                self.go_to(cursor);
            }
            _ => {}
        }
    }
}

/// What an input of several lines takes of this text.
fn cleaned(text: &str) -> String {
    let mut cleaned = String::with_capacity(text.len());
    Input::lines(&mut cleaned).paste(text);
    cleaned
}

impl BoardView {
    /// The text in the Text Box that differs from that in the form below it, and its field.
    fn written(&self) -> Option<(TextTarget, &str)> {
        let text_box = self.text_box.as_ref()?;
        let is_changed = text_box.is_changed();
        is_changed.then_some((text_box.target, text_box.text.as_str()))
    }

    /// The form for a new item with what is in the Text Box.
    pub(super) fn new_item_as_written(&self) -> Option<NewItemForm> {
        let mut form = self.new_item.clone()?;
        if let Some((TextTarget::NewItem(field), text)) = self.written() {
            form.set_long_text(field, text.to_string());
        }
        Some(form)
    }

    /// What is in the Text Box for `target`, and not yet in the overlay below it.
    pub(super) fn written_in(&self, target: TextTarget) -> Option<&str> {
        let (of, text) = self.written()?;
        (of == target).then_some(text)
    }

    /// The text of an overlay that has no other field.
    pub(super) fn only_text(&mut self, target: TextTarget) -> Option<&mut String> {
        match target {
            TextTarget::Prompt => Some(&mut self.prompt_form.as_mut()?.text),
            TextTarget::Note => Some(&mut self.note_form.as_mut()?.text),
            TextTarget::Planner => Some(&mut self.planner.input),
            TextTarget::NewItem(_) | TextTarget::Rework | TextTarget::Retro => None,
        }
    }

    pub(super) fn is_writing_notes(&self) -> bool {
        let text_box = self.text_box.as_ref();
        text_box.is_some_and(|text_box| text_box.target == TextTarget::Retro)
    }

    /// Whether the notes have a draft that the human has not edited yet.
    pub fn has_unedited_draft(&self) -> bool {
        let retro = self.retro.as_ref();
        retro.is_some_and(|retro| retro.work.unedited_draft)
    }

    /// The text that a click on `target` opens in the Text Box: a field or an input for a long
    /// text, or the hint for the key that opens it in the editor.
    pub(super) fn text_behind(&self, target: Target) -> Option<TextTarget> {
        let modal = self.active_modal()?;
        if self.form_waits(modal).is_some() {
            return None;
        }
        let field = match (target, modal) {
            (Target::Field(field), _) => field,
            (Target::Input, Modal::PromptForm) => return Some(TextTarget::Prompt),
            (Target::Input, Modal::NoteForm) => return Some(TextTarget::Note),
            (Target::Input, Modal::Planner) => return Some(TextTarget::Planner),
            (Target::Key(KeyCode::Enter, _), Modal::NewItem) => {
                FormField::NewItem(self.new_item.as_ref()?.field)
            }
            (Target::Key(KeyCode::Enter, _), Modal::ReworkForm) => {
                FormField::Rework(self.rework_form.as_ref()?.field)
            }
            (Target::Key(KeyCode::Char(key), _), Modal::Retro) => {
                // Nobody writes a draft into the document before the human has edited it.
                let edits = key == 'e' || key == 'w' && self.has_unedited_draft();
                let asks = self.retro.as_ref()?.asks();
                let is_open = edits && !asks && self.joined.is_none();
                return is_open.then_some(TextTarget::Retro);
            }
            _ => return None,
        };
        match field {
            FormField::NewItem(field) if field.is_long_text() => Some(TextTarget::NewItem(field)),
            FormField::Rework(ReworkField::Reason) => Some(TextTarget::Rework),
            _ => None,
        }
    }
}

impl App {
    /// Open the Text Box for this text, over the overlay that it is in.
    pub(super) fn open_text_box(&mut self, target: TextTarget) {
        let view = &mut self.view;
        let text_box = match target {
            TextTarget::NewItem(field) => {
                view.focus(FormField::NewItem(field));
                let form = view.new_item.as_ref();
                let text = form.and_then(|form| form.long_text(field));
                text.map(|text| TextBox::new(target, text))
            }
            TextTarget::Rework => {
                view.focus(FormField::Rework(ReworkField::Reason));
                let form = view.rework_form.as_ref();
                form.map(|form| TextBox::new(target, &form.text))
            }
            TextTarget::Retro => {
                let retro = view.retro.as_ref();
                retro.map(|retro| TextBox::of_notes(&retro.work.notes))
            }
            TextTarget::Prompt | TextTarget::Note | TextTarget::Planner => {
                let text = view.only_text(target);
                text.map(|text| TextBox::new(target, text))
            }
        };
        if text_box.is_none() {
            return;
        }
        view.text_box = text_box;
        view.asks_to_discard = false;
        view.clear_status();
        self.let_go_of_scroll();
    }

    pub(super) fn key_text_box(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        let is_control = modifiers.contains(KeyModifiers::CONTROL);
        match code {
            // The first one has asked, if there is anything to lose.
            KeyCode::Esc => {
                // What was kept while it was written goes as well.
                self.take_text_box();
            }
            KeyCode::Char('s') if is_control => self.finish_text_box(),
            KeyCode::Char('e') if is_control => self.go_on_in_editor(),
            _ => {
                if let Some(text_box) = &mut self.view.text_box {
                    text_box.press(code, modifiers);
                }
            }
        }
    }

    fn take_text_box(&mut self) -> Option<TextBox> {
        let text_box = self.view.text_box.take();
        self.has_texts_to_keep |= text_box.is_some();
        text_box
    }

    /// Put the text where it belongs.
    fn finish_text_box(&mut self) {
        let Some(text_box) = self.take_text_box() else {
            return;
        };
        let target = text_box.target;
        // A draft can be fine as it is. Now the human has seen it.
        let was_draft = target == TextTarget::Retro && self.view.has_unedited_draft();
        if text_box.is_changed() || was_draft {
            let (text, failure) = (text_box.text, None);
            self.apply_long_text(target, EditedText { text, failure });
        }
    }

    /// Put the text where it belongs as well, in case the editor fails.
    fn go_on_in_editor(&mut self) {
        let Some(text_box) = self.take_text_box() else {
            return;
        };
        let (target, is_changed) = (text_box.target, text_box.is_changed());
        let initial = text_box.text;
        if target == TextTarget::Retro {
            // The human is not done with a draft before the editor closes.
            if is_changed {
                self.set_retro_notes(&initial);
            }
            self.edit_retro();
            return;
        }
        if is_changed {
            let (text, failure) = (initial.clone(), None);
            self.apply_long_text(target, EditedText { text, failure });
        }
        self.long_text_request = Some(TextEditRequest { target, initial });
    }

    /// Save what the human writes in the Text Box, what has become of it once that closes, and the
    /// notes of a Retrospective, also on the boards that were left: the planner may have sent its
    /// draft there. All drafts are saved when the board ends, but a crash leaves no time for that.
    pub fn keep_texts(&mut self) {
        for app in self.left.values_mut() {
            app.keep_texts();
        }
        let is_due = std::mem::take(&mut self.has_texts_to_keep);
        let text_box = self.view.text_box.as_mut();
        let changed = text_box.filter(|text_box| !text_box.is_kept);
        let kept_at = self.text_kept_at;
        if !is_due {
            let Some(text_box) = changed else {
                return;
            };
            if kept_at.is_some_and(|at| at.elapsed() < KEEP_INTERVAL) {
                return;
            }
            text_box.is_kept = true;
        }
        self.text_kept_at = Some(Instant::now());
        self.save_own_drafts();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::unsaved_dir;
    use crate::service::{load_form_draft, remove_form_draft};
    use crate::tui::app::drafts::{new_item_key, note_key, planner_key, prompt_key, rework_key};
    use crate::tui::app::test_support::{app_in_review, test_app};
    use crate::tui::app::{NewItemField, NoteAction, SpawnKind};

    /// A text in the upper left corner of a screen of this size.
    fn written(text: &str, width: u16, height: u16) -> TextBox {
        let text_box = TextBox::new(TextTarget::Rework, text);
        text_box.show_in(Rect::new(0, 0, width, height));
        text_box
    }

    fn press(text_box: &mut TextBox, keys: &[KeyCode]) {
        for key in keys {
            text_box.press(*key, KeyModifiers::NONE);
            text_box.show_in(text_box.area.get());
        }
    }

    /// The text with a `|` at the cursor.
    fn with_cursor(text_box: &TextBox) -> String {
        let (before, behind) = text_box.text.split_at(text_box.cursor.at);
        format!("{before}|{behind}")
    }

    /// Where the cursor is on the screen.
    fn place(text_box: &TextBox) -> (u16, u16) {
        let (_, at) = text_box.show_in(text_box.area.get());
        (at.x, at.y)
    }

    /// What a terminal shows as one character, with its width.
    const SYMBOLS: [(&str, u16); 8] = [
        ("a", 1),
        ("汉", 2),
        ("，", 2),
        ("（", 2),
        // With a skin tone, a family, a flag and a letter with its accent.
        ("👍🏽", 2),
        ("👨\u{200d}👩\u{200d}👧", 2),
        ("🇨🇦", 2),
        ("e\u{301}", 1),
    ];

    #[test]
    fn the_keys_take_every_character_as_a_whole() {
        for (symbol, width) in SYMBOLS {
            let text = format!("重{symbol}y");
            let mut text_box = written(&text, 20, 4);
            press(&mut text_box, &[KeyCode::Left]);
            assert_eq!(with_cursor(&text_box), format!("重{symbol}|y"));
            assert_eq!(place(&text_box), (2 + width, 0), "{symbol}");
            press(&mut text_box, &[KeyCode::Left]);
            assert_eq!(with_cursor(&text_box), format!("重|{symbol}y"));
            assert_eq!(place(&text_box), (2, 0), "{symbol}");

            let mut deleted = text_box.clone();
            press(&mut deleted, &[KeyCode::Delete]);
            assert_eq!(with_cursor(&deleted), "重|y", "{symbol}");
            press(&mut text_box, &[KeyCode::Right, KeyCode::Backspace]);
            assert_eq!(with_cursor(&text_box), "重|y", "{symbol}");

            // Each cell of it leads to the place before it.
            let mut text_box = written(&text, 20, 4);
            for x in 2..2 + width {
                text_box.click(Position { x, y: 0 });
                assert_eq!(with_cursor(&text_box), format!("重|{symbol}y"), "{x}");
            }
            let x = 2 + width;
            text_box.click(Position { x, y: 0 });
            assert_eq!(with_cursor(&text_box), format!("重{symbol}|y"));
        }
    }

    #[test]
    fn nothing_happens_at_the_ends_of_the_text() {
        let mut text_box = written("ab", 20, 4);
        press(&mut text_box, &[KeyCode::Right, KeyCode::Delete]);
        assert_eq!(with_cursor(&text_box), "ab|");
        let to_the_start = [KeyCode::Home, KeyCode::Left, KeyCode::Backspace];
        press(&mut text_box, &to_the_start);
        press(&mut text_box, &[KeyCode::Up, KeyCode::PageUp]);
        assert_eq!(with_cursor(&text_box), "|ab");
        assert!(!text_box.is_changed() && text_box.is_kept);
        // Nor for the keys of the board, and those that only belong to others.
        text_box.press(KeyCode::Char('q'), KeyModifiers::CONTROL);
        text_box.press(KeyCode::Char('q'), KeyModifiers::ALT);
        press(&mut text_box, &[KeyCode::F(1), KeyCode::Tab]);
        assert!(!text_box.is_changed());
    }

    /// 重试全部失
    /// 败时，用户
    /// ok
    /// 能看到
    const IN_ROWS: &str = "重试全部失败时，用户\nok\n能看到";

    #[test]
    fn the_cursor_moves_by_the_rows_on_the_screen() {
        let mut text_box = written(IN_ROWS, 11, 8);
        assert_eq!(place(&text_box), (6, 3));
        // It comes back to its column behind a shorter row.
        press(&mut text_box, &[KeyCode::Up]);
        assert_eq!(place(&text_box), (2, 2));
        press(&mut text_box, &[KeyCode::Up]);
        assert_eq!(place(&text_box), (6, 1));
        assert_eq!(with_cursor(&text_box), IN_ROWS.replace("，", "，|"));
        press(&mut text_box, &[KeyCode::Up]);
        assert_eq!(with_cursor(&text_box), IN_ROWS.replace("全部", "全|部"));
        // `End` stays in the row, although the text goes on in the next one.
        press(&mut text_box, &[KeyCode::End]);
        assert_eq!(place(&text_box), (10, 0));
        assert_eq!(with_cursor(&text_box), IN_ROWS.replace("失", "失|"));
        press(&mut text_box, &[KeyCode::Down, KeyCode::Home]);
        assert_eq!(place(&text_box), (0, 1));
        assert_eq!(with_cursor(&text_box), IN_ROWS.replace("失", "失|"));
        press(&mut text_box, &[KeyCode::Backspace]);
        assert_eq!(text_box.text(), IN_ROWS.replace("失", ""));
        // A line break is one character as well.
        let mut text_box = written("one\ntwo", 11, 8);
        press(&mut text_box, &[KeyCode::Up, KeyCode::End, KeyCode::Delete]);
        assert_eq!(with_cursor(&text_box), "one|two");
    }

    #[test]
    fn a_click_puts_the_cursor_where_it_was() {
        let mut text_box = TextBox::new(TextTarget::Rework, IN_ROWS);
        text_box.show_in(Rect::new(5, 3, 11, 8));
        for ((x, y), expected) in [
            ((5, 3), "|重试"),
            ((8, 3), "重|试"),
            ((9, 4), "败时|，"),
            ((15, 4), "用户|\n"),
            ((15, 5), "ok|\n"),
            ((5, 6), "\n|能"),
            // Below the text.
            ((5, 9), "看到|"),
        ] {
            text_box.click(Position { x, y });
            let shown = with_cursor(&text_box);
            assert!(shown.contains(expected), "{x}, {y}: {shown}");
        }
        text_box.click(Position { x: 9, y: 4 });
        press(&mut text_box, &[KeyCode::Char('，'), KeyCode::Enter]);
        assert_eq!(text_box.text(), IN_ROWS.replace("，", "，\n，"));
    }

    /// Whatever is done and however narrow it is: the cursor is on the screen, in the row that it
    /// belongs to.
    #[test]
    fn the_cursor_is_always_on_the_screen() {
        let text = "重试全部，失败时 upload（日志） 👍🏽👨\u{200d}👩\u{200d}👧 ends\n\n\tand e\u{301}t cetera  ";
        let keys = [
            KeyCode::Up,
            KeyCode::PageUp,
            KeyCode::End,
            KeyCode::Right,
            KeyCode::Char('，'),
            KeyCode::PageDown,
            KeyCode::Backspace,
            KeyCode::Left,
            KeyCode::Enter,
            KeyCode::Home,
            KeyCode::Down,
            KeyCode::Delete,
        ];
        for (width, height) in (3..40).flat_map(|width| [(width, 1), (width, 3)]) {
            let mut text_box = written(text, width, height);
            for (step, key) in keys.iter().cycle().take(5 * keys.len()).enumerate() {
                press(&mut text_box, &[*key]);
                if step % 7 == 0 {
                    text_box.scroll(if step % 2 == 0 { 1 } else { -2 });
                }
                let (x, y) = place(&text_box);
                let case = format!("{width}x{height}, {step}: {key:?}");
                assert!(x < width && y < height, "{case}: {x}, {y}");
                // A click there does not move it. Only blanks can hang over the edge, and that leads
                // to the place before them.
                let mut clicked = text_box.clone();
                clicked.click(Position { x, y });
                let (clicked_x, clicked_y) = place(&clicked);
                assert_eq!(clicked_y, y, "{case}");
                let before = &text_box.text[..text_box.cursor.at];
                let is_behind_blank = before.ends_with([' ', '\t']);
                assert!(
                    clicked_x == x || is_behind_blank,
                    "{case}: {clicked_x}, {x}"
                );
            }
        }
    }

    #[test]
    fn a_long_text_is_scrolled_and_turned_over_by_pages() {
        let lines: Vec<String> = (1..=20).map(|line| format!("line {line}")).collect();
        let mut text_box = written(&lines.join("\n"), 20, 5);
        assert_eq!(text_box.top(), 15);
        press(&mut text_box, &[KeyCode::PageUp]);
        assert_eq!((text_box.top(), place(&text_box)), (15, (7, 0)));
        press(&mut text_box, &[KeyCode::PageUp]);
        assert_eq!((text_box.top(), place(&text_box)), (11, (7, 0)));
        press(&mut text_box, &[KeyCode::PageDown]);
        assert_eq!((text_box.top(), place(&text_box)), (11, (7, 4)));

        // The cursor is taken along at the edge of what is on the screen.
        assert!(text_box.scroll(-3));
        assert_eq!((text_box.top(), place(&text_box)), (8, (7, 4)));
        assert!(text_box.scroll(1));
        assert_eq!((text_box.top(), place(&text_box)), (9, (7, 3)));
        assert!(text_box.scroll(100));
        assert_eq!((text_box.top(), place(&text_box)), (15, (7, 0)));
        assert!(!text_box.scroll(1), "that was the end");
        assert!(text_box.scroll(-100) && !text_box.scroll(-1));
        assert_eq!((text_box.top(), place(&text_box)), (0, (6, 4)));
        assert!(!text_box.is_changed());
    }

    #[test]
    fn a_paste_goes_in_as_a_whole_at_the_cursor() {
        let mut text_box = written("- 一\n- 三", 20, 6);
        press(&mut text_box, &[KeyCode::Up, KeyCode::End]);
        text_box.paste("\r\n- \x1b二\r\n- \t2½\x07");
        assert_eq!(with_cursor(&text_box), "- 一\n- 二\n- \t2½|\n- 三");
        press(&mut text_box, &[KeyCode::Backspace]);
        assert_eq!(text_box.text(), "- 一\n- 二\n- \t2\n- 三");
    }

    fn key(app: &mut App, code: KeyCode) {
        app.handle_key(code, KeyModifiers::NONE);
    }

    /// The board ends without a word, and is opened again.
    #[test]
    fn a_text_is_still_there_after_a_crash() {
        // A name of its own, because all tests share the directory for what is not submitted.
        let slug = format!("s408-crash-{}", std::process::id());
        let new_item = TextTarget::NewItem(NewItemField::Acceptance);
        // Only a message needs an agent. With one, a Rework asks Herdr about it.
        let open_form = |app: &mut App, open: char| {
            let agent = (open == 'p').then(|| "dev".to_string());
            app.view.items[0].agent_name = agent;
            key(app, KeyCode::Char(open));
        };
        for (target, open, draft) in [
            (new_item, 'n', new_item_key().to_string()),
            (TextTarget::Rework, 'w', rework_key("S-1")),
            (TextTarget::Prompt, 'p', prompt_key("S-1")),
            (TextTarget::Note, 'b', note_key("S-1", NoteAction::Block)),
            (TextTarget::Planner, 'G', planner_key().to_string()),
        ] {
            let mut app = app_in_review(&slug);
            let board = app.board.clone();
            let kept = || load_form_draft(&unsaved_dir(), &board, &draft);
            let _ = remove_form_draft(&unsaved_dir(), &board, &draft);

            open_form(&mut app, open);
            app.open_text_box(target);
            app.keep_texts();
            assert_eq!(kept(), None, "nothing is written yet");
            app.handle_paste("重试，\nand");
            app.keep_texts();
            assert!(kept().is_some(), "{target:?}");

            // At most once a second, but nothing is forgotten.
            key(&mut app, KeyCode::Char('!'));
            app.keep_texts();
            assert!(!kept().expect("a draft").to_string().contains("and!"));
            app.text_kept_at = Instant::now().checked_sub(KEEP_INTERVAL);
            app.keep_texts();
            assert!(kept().expect("a draft").to_string().contains("and!"));
            drop(app);

            let mut app = app_in_review(&slug);
            open_form(&mut app, open);
            app.open_text_box(target);
            let text = app.view.text_box.as_ref().map(TextBox::text);
            assert_eq!(text, Some("重试，\nand!"));
            // Who discards what is new since then gets that back.
            app.handle_paste("?");
            app.text_kept_at = None;
            app.keep_texts();
            assert!(kept().expect("a draft").to_string().contains("and!?"));
            key(&mut app, KeyCode::Esc);
            assert!(app.view.asks_to_discard && app.view.text_box.is_some());
            key(&mut app, KeyCode::Esc);
            assert!(app.view.text_box.is_none());
            app.keep_texts();
            assert!(!kept().expect("a draft").to_string().contains("and!?"));

            // With the form, all of it goes.
            key(&mut app, KeyCode::Esc);
            key(&mut app, KeyCode::Esc);
            assert!(!app.has_modal());
            assert_eq!(kept(), None);
        }
    }

    /// The keys of the form do what they did before there was a Text Box.
    #[test]
    fn enter_in_the_form_still_opens_the_editor_and_keys_write_into_the_field() {
        let mut app = test_app();
        key(&mut app, KeyCode::Char('n'));
        app.view
            .focus(FormField::NewItem(NewItemField::Description));
        key(&mut app, KeyCode::Char('a'));
        app.handle_paste("b\nc");
        key(&mut app, KeyCode::Backspace);
        key(&mut app, KeyCode::Enter);
        assert!(app.view.text_box.is_none());
        let request = app.take_long_text_request().expect("the editor");
        assert_eq!(request.initial, "ab\n");
        assert_eq!(
            request.target,
            TextTarget::NewItem(NewItemField::Description)
        );
    }

    /// Where there is only one text, the keys write at its end, and Enter sends it.
    #[test]
    fn a_message_or_a_note_still_takes_the_keys_as_before() {
        for (open, target) in [
            ('p', TextTarget::Prompt),
            ('b', TextTarget::Note),
            ('G', TextTarget::Planner),
        ] {
            let mut app = app_in_review("s411-keys");
            app.config.sprint_planner.command = Some("true".to_string());
            app.view.items[0].agent_name = Some("dev".to_string());
            key(&mut app, KeyCode::Char(open));
            key(&mut app, KeyCode::Char('a'));
            app.handle_paste("b\nc");
            let no_effect = [KeyCode::Left, KeyCode::Home, KeyCode::Delete, KeyCode::Tab];
            for code in no_effect {
                key(&mut app, code);
            }
            key(&mut app, KeyCode::Backspace);
            key(&mut app, KeyCode::Char('e'));
            assert!(app.view.text_box.is_none(), "{open}");
            let text = app.view.only_text(target).expect("the input");
            assert_eq!(text, "ab\ne", "{open}");

            // What comes from the box is a text like any other.
            app.open_text_box(target);
            key(&mut app, KeyCode::Up);
            key(&mut app, KeyCode::Char('!'));
            app.handle_key(KeyCode::Char('s'), KeyModifiers::CONTROL);
            key(&mut app, KeyCode::Char('?'));
            let text = app.view.only_text(target).expect("the input");
            assert_eq!(text, "a!b\ne?", "{open}");
            if target == TextTarget::Prompt {
                // As if another one was on its way, so that this one goes nowhere.
                app.starting.insert("S-1".to_string(), SpawnKind::Prompt);
            }
            key(&mut app, KeyCode::Enter);
            assert!(app.view.text_box.is_none(), "{open}");
            assert!(app.take_long_text_request().is_none(), "{open}");
            match target {
                TextTarget::Prompt => assert_eq!(app.view.status, "S-1: messaging…"),
                TextTarget::Note => assert_eq!(app.view.status, "S-1 blocked"),
                _ => {
                    let sent = app.view.planner.messages.last().expect("a message");
                    assert_eq!(sent.text, "a!b\ne?");
                    assert!(app.view.planner.busy);
                }
            }
        }
    }

    #[test]
    fn the_editor_goes_on_with_what_is_in_the_box() {
        for (open, target) in [
            ('n', TextTarget::NewItem(NewItemField::Description)),
            ('p', TextTarget::Prompt),
            ('b', TextTarget::Note),
            ('G', TextTarget::Planner),
        ] {
            let mut app = app_in_review("s411-editor");
            app.view.items[0].agent_name = Some("dev".to_string());
            key(&mut app, KeyCode::Char(open));
            app.open_text_box(target);
            app.handle_paste("a\nb");
            app.handle_key(KeyCode::Char('e'), KeyModifiers::CONTROL);
            assert!(app.view.text_box.is_none(), "{open}");
            let request = app.take_long_text_request().expect("the editor");
            assert_eq!((request.target, request.initial.as_str()), (target, "a\nb"));
            // Also if the editor fails.
            let form = app.view.new_item.as_ref();
            let description = form.map(|form| form.description.clone());
            let text = app.view.only_text(target).cloned().or(description);
            assert_eq!(text.as_deref(), Some("a\nb"), "{open}");
        }
    }
}
