//! What the dialog about a push has to say, and the lines of it that a frame shows.
//!
//! A hook can write any amount, and all of it can be read here. So the text has parts, and a frame
//! reads only those that are near the lines on the screen.

use std::rc::Rc;

use jiff::Timestamp;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use super::i18n::{fill, status_label, tr};
use super::joined::clock;
use super::push::{commit_count, item_count};
use super::theme::{accent, muted_text, red, yellow};
use super::wrap::{blanks, hanging, wrapped};
use crate::domain::short_commit;
use crate::service::push::PushPlan;
use crate::service::push_apart::Outcome;
use crate::tui::app::{PushDialog, PushShows};

/// The text of a dialog in lines of one width.
pub(super) struct PushText<'a> {
    dialog: &'a PushDialog,
    width: usize,
    /// How many parts it has.
    parts: u64,
}

/// Where the lines on the screen are in the text: `at` the start if it is 0, and at the end if it
/// is as much as `of`. If both are 0, all of it is on the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Position {
    pub at: u16,
    pub of: u16,
    /// Nobody knows how many lines a text of several parts has.
    is_percent: bool,
}

impl Position {
    pub fn text(self) -> String {
        match self.is_percent {
            true => format!("{}%", self.at),
            false => format!("{}/{}", self.at, self.of),
        }
    }
}

impl<'a> PushText<'a> {
    pub fn of(dialog: &'a PushDialog, width: usize) -> Self {
        let mut read = dialog.read.borrow_mut();
        if read.width != width {
            read.width = width;
            read.parts.clear();
        }
        let parts = dialog.parts();
        Self {
            dialog,
            width,
            parts,
        }
    }

    /// How many lines it has. One of several parts has more than a window has room for.
    pub fn height(&self) -> u16 {
        match self.parts {
            1 => to_u16(self.rows(0).len()),
            _ => u16::MAX,
        }
    }

    fn rows(&self, part: u64) -> Rc<[Line<'static>]> {
        let mut read = self.dialog.read.borrow_mut();
        let lines = || part_lines(self.dialog, part, self.width).into();
        read.parts.entry(part).or_insert_with(lines).clone()
    }

    /// The lines that fit into `height`, from where the human has scrolled to.
    pub fn show(&self, height: u16) -> (Vec<Line<'static>>, Position) {
        let (first, scroll) = (&self.dialog.first, &self.dialog.scroll);
        if let Some((at, of)) = self.dialog.goes_to.take() {
            self.go_to(at, of, height);
        }
        self.keep_in_range(height);
        self.keep_near(height.max(16));
        self.keep_in_range(height);

        let mut lines = Vec::new();
        let (mut above, mut part) = (usize::from(scroll.get()), first.get());
        while part < self.parts && lines.len() < usize::from(height) {
            let rows = self.rows(part);
            let room = usize::from(height) - lines.len();
            lines.extend(rows.iter().skip(above).take(room).cloned());
            above = above.saturating_sub(rows.len());
            part += 1;
        }
        let position = self.position(height);
        let near = first.get()..=part;
        let mut read = self.dialog.read.borrow_mut();
        read.parts.retain(|part, _| near.contains(part));
        (lines, position)
    }

    /// Go to the place `at` of a scroll bar whose last one is `of`, or if the text is there already,
    /// a tenth of the way to the next one further. The bar of a small window has only a few places,
    /// and hundreds of pages can be between two of them.
    fn go_to(&self, at: u16, of: u16, height: u16) {
        const STEPS: u64 = 10;
        if at >= of {
            self.dialog.go_to_end();
            return;
        }
        let (at, of) = (u64::from(at) * STEPS, u64::from(of) * STEPS);
        let place = |step: u64| {
            let at = at + step;
            let share = |rows: usize, at: u64| to_u16((rows as u64 * at / of) as usize);
            if self.parts == 1 {
                let hidden = self.rows(0).len().saturating_sub(height.into());
                return (0, share(hidden, at));
            }
            let part = at * self.parts / of;
            (part, share(self.rows(part).len(), at * self.parts % of))
        };
        let now = self.top();
        let next = (0..STEPS).map(place).find(|place| *place > now);
        let (part, row) = next.unwrap_or_else(|| place(0));
        self.dialog.first.set(part);
        self.dialog.scroll.set(row);
    }

    /// The first line on the screen: its part, and its place in there.
    fn top(&self) -> (u64, u16) {
        let (mut part, mut row) = (self.dialog.first.get(), self.dialog.scroll.get());
        while part + 1 < self.parts {
            let rows = to_u16(self.rows(part).len());
            let Some(rest) = row.checked_sub(rows) else {
                break;
            };
            (part, row) = (part + 1, rest);
        }
        (part, row)
    }

    /// How many lines there are from the first part on. Ends with the first part that has more than
    /// `enough`, so all of them are counted only if there are no more.
    fn count_to(&self, enough: usize) -> usize {
        let mut count = 0;
        for part in self.dialog.first.get()..self.parts {
            count += self.rows(part).len();
            if count > enough {
                break;
            }
        }
        count
    }

    /// Past the end is at the end. Otherwise the keys that went there would have to be taken back
    /// before anything moves again.
    fn keep_in_range(&self, height: u16) {
        let (scroll, height) = (&self.dialog.scroll, usize::from(height));
        let count = self.count_to(usize::from(scroll.get()) + height);
        let last = to_u16(count.saturating_sub(height));
        scroll.set(scroll.get().min(last));
    }

    /// Have the lines above those on the screen at hand for the next key, and begin to count at a
    /// later part once they are many.
    ///
    /// Each time, this moves the offset by several lines: the wheel takes the end for reached if a
    /// line down leaves the offset as it was.
    fn keep_near(&self, page: u16) {
        let (first, scroll) = (&self.dialog.first, &self.dialog.scroll);
        if scroll.get() < 2 * page {
            while first.get() > 0 && scroll.get() < 4 * page {
                first.set(first.get() - 1);
                let rows = to_u16(self.rows(first.get()).len());
                scroll.set(scroll.get().saturating_add(rows));
            }
            return;
        }
        let (mut part, mut left) = (first.get(), scroll.get());
        while part + 1 < self.parts {
            let rows = to_u16(self.rows(part).len());
            match left.checked_sub(rows) {
                Some(rest) if rest >= 4 * page => (part, left) = (part + 1, rest),
                _ => break,
            }
        }
        if scroll.get() - left >= 2 * page {
            first.set(part);
            scroll.set(left);
        }
    }

    fn position(&self, height: u16) -> Position {
        let (first, scroll) = (self.dialog.first.get(), self.dialog.scroll.get());
        let end = usize::from(scroll) + usize::from(height);
        let count = self.count_to(end);
        if self.parts == 1 {
            return Position {
                at: scroll,
                of: to_u16(count.saturating_sub(height.into())),
                is_percent: false,
            };
        }
        let percent = |at, of| Position {
            at,
            of,
            is_percent: true,
        };
        match (first == 0 && scroll == 0, count <= end) {
            (true, true) => return percent(0, 0),
            (true, false) => return percent(0, 100),
            (false, true) => return percent(100, 100),
            (false, false) => {}
        }
        let (part, row) = self.top();
        let in_part = usize::from(row) * 100 / self.rows(part).len().max(1);
        let all = (part * 100 + in_part as u64) / self.parts;
        percent(all.clamp(1, 99) as u16, 100)
    }
}

fn to_u16(lines: usize) -> u16 {
    u16::try_from(lines).unwrap_or(u16::MAX)
}

/// One part of everything that the dialog has to say, in lines of at most `inner_width` columns.
fn part_lines(dialog: &PushDialog, part: u64, inner_width: usize) -> Vec<Line<'static>> {
    match &dialog.shows {
        PushShows::Asking => wrapped(
            [
                heading(tr("Asking the remote what it lacks…"), accent()),
                Line::from(""),
                Line::from(tr("Nothing is pushed before you have confirmed it.")),
            ],
            inner_width,
        ),
        PushShows::Plan(plan) => plan_lines(plan, inner_width),
        PushShows::UnderWay(push) => {
            let commits = commit_count(push.confirmed.commits);
            let since = clock(push.began_at, Timestamp::now());
            let what = fill(
                "Pushing {} to {} since {}",
                &[commits, push.confirmed.place(), since],
            );
            let rest = "It goes on while you use the board, and also if you close it. The status \
                        line says what has come of it.";
            wrapped(
                [
                    heading(&what, accent()),
                    Line::from(""),
                    Line::from(tr(rest)),
                ],
                inner_width,
            )
        }
        PushShows::Pushed(push) => {
            let commits = commit_count(push.confirmed.commits);
            let place = push.confirmed.place();
            let what = fill("Pushed {} to {}", &[commits, place.clone()]);
            let mut lines = vec![heading(&what, accent()), Line::from("")];
            if let Some(Outcome::Pushed { left, warnings }) = &push.outcome {
                if *left > 0 {
                    let left = commit_count(*left);
                    let text = fill("Merged meanwhile and not pushed yet: {}", &[left]);
                    lines.push(Line::from(text));
                } else if warnings.is_empty() {
                    lines.push(Line::from(fill("{} has all that is merged", &[&place])));
                }
                if !warnings.is_empty() && lines.len() > 2 {
                    lines.push(Line::from(""));
                }
                for warning in warnings {
                    let style = Style::default().fg(muted_text());
                    lines.push(Line::styled(warning.clone(), style));
                }
            }
            wrapped(lines, inner_width)
        }
        PushShows::Failed { push, why, said } => {
            let wrote = match said.part(part) {
                // Blank lines at the end of all of it say nothing.
                Ok(wrote) if part + 1 >= said.parts() => wrote.trim_end().to_string(),
                Ok(wrote) => wrote,
                Err(error) => error.to_string(),
            };
            if part > 0 {
                return wrapped(plain(&wrote), inner_width);
            }
            let title = match push {
                Some(push) => fill("The push to {} has failed", &[push.confirmed.place()]),
                None => tr("This cannot be pushed").to_string(),
            };
            let mut lines = vec![heading(&title, red()), Line::from("")];
            lines.extend(plain(why));
            if !wrote.is_empty() {
                let what = tr("What Git and the `pre-push` hook wrote:");
                let quoted = Style::default().fg(muted_text());
                lines.extend([Line::from(""), Line::styled(what, quoted)]);
                lines.extend(plain(&wrote));
            }
            wrapped(lines, inner_width)
        }
    }
}

fn heading(text: &str, color: ratatui::style::Color) -> Line<'static> {
    let style = Style::default().fg(color).add_modifier(Modifier::BOLD);
    Line::styled(text.to_string(), style)
}

/// The lines of a text from elsewhere, without what a terminal takes for commands.
fn plain(text: &str) -> Vec<Line<'static>> {
    let lines = text.lines().map(|line| {
        // Of a line that was written over, such as a progress in percent, the last state counts.
        let line = line.trim_end_matches('\r');
        let line = line.rsplit('\r').next().unwrap_or_default();
        Line::from(without_escapes(&line.replace('\t', "    ")))
    });
    lines.collect()
}

/// `line` without colours and other control characters, which a hook may write.
fn without_escapes(line: &str) -> String {
    let mut plain = String::new();
    let mut characters = line.chars().peekable();
    while let Some(character) = characters.next() {
        if character == '\x1b' && characters.next_if_eq(&'[').is_some() {
            // Up to the letter that says what it does.
            characters.by_ref().find(|it| matches!(it, '@'..='~'));
        } else if !character.is_control() {
            plain.push(character);
        }
    }
    plain
}

/// Where it goes, and everything that goes there.
fn plan_lines(plan: &PushPlan, width: usize) -> Vec<Line<'static>> {
    let place = plan.place();
    let unpushed = &plan.unpushed;
    let question = match unpushed.commits {
        0 => heading(&fill("{} has all that is merged", &[&place]), accent()),
        commits => {
            let values = [commit_count(commits), place.clone()];
            heading(&fill("Push {} to {}?", &values), yellow())
        }
    };
    let mut lines = vec![question];
    let addresses = plan.addresses.iter();
    lines.extend(addresses.map(|address| Line::from(fill("Address: {}", &[address]))));
    if let Some(compared) = &plan.compared_with {
        lines.push(Line::from(fill(
            "Compared with {} (the first push address)",
            &[compared],
        )));
    }
    let commit = short_commit(&plan.commit);
    if unpushed.commits == 0 {
        lines.push(Line::from(fill("It is at {} there.", &[commit])));
        return wrapped(lines, width);
    }
    lines.push(Line::from(match &plan.remote_commit {
        Some(there) => fill(
            "It is at {} there, and then at {}.",
            &[short_commit(there), commit],
        ),
        None => fill(
            "There is no such branch yet; the push creates it at {}.",
            &[commit],
        ),
    }));
    lines.push(Line::from(""));
    let items = match unpushed.items.len() {
        0 => tr("No item of this board was merged with them.").to_string(),
        items => fill("With the work of {}:", &[item_count(items)]),
    };
    lines.push(Line::from(items));
    let mut lines = wrapped(lines, width);
    for item in &unpushed.items {
        let key = Span::raw(format!("- {} ", item.key));
        let text = format!("{} · {}", item.title, status_label(item.status));
        let indent = blanks(&key);
        lines.extend(hanging(key, indent, &text, Style::default(), width));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::service::push_apart::Said;

    #[test]
    fn what_a_hook_writes_is_shown_without_its_colours() {
        let said = "\x1b[31mred\x1b[0m\ttext\r\nWriting 10%\rWriting 100%\n\x07bell";
        let lines: Vec<String> = plain(said).iter().map(ToString::to_string).collect();
        assert_eq!(lines, ["red    text", "Writing 100%", "bell"]);
    }

    #[test]
    fn a_push_that_ended_well_says_where_it_went_and_what_is_left() {
        use crate::service::push_apart::BoardPush;
        use crate::tui::ui::modal_hints::tests::unpushed;
        let mut plan = PushPlan::sample("/origin.git", unpushed(2));
        plan.remote = "origin".to_string();
        plan.remote_branch = "main".to_string();
        let showed = |left, warnings: &[&str]| {
            let warnings = warnings.iter().map(|it| it.to_string()).collect();
            let push = BoardPush::sample(&plan, Some(Outcome::Pushed { left, warnings }));
            let dialog = PushDialog::new(PushShows::Pushed(Box::new(push)));
            let (lines, _) = PushText::of(&dialog, 60).show(20);
            let lines: Vec<String> = lines.iter().map(ToString::to_string).collect();
            lines.join("\n")
        };

        let all = showed(0, &[]);
        assert!(all.contains("Pushed 4 commits to origin/main"), "{all}");
        assert!(all.contains("origin/main has all that is merged"), "{all}");
        let left = showed(2, &["注意"]);
        assert!(
            left.contains("Merged meanwhile and not pushed yet: 2 commits"),
            "{left}"
        );
        assert!(left.contains("注意"), "{left}");
        let unknown = showed(0, &["cannot tell whether anything was merged meanwhile"]);
        assert!(!unknown.contains("has all that is merged"), "{unknown}");
        assert!(unknown.contains("cannot tell"), "{unknown}");
    }

    fn failed(text: &str) -> PushDialog {
        PushDialog::new(PushShows::Failed {
            push: None,
            why: "no".to_string(),
            said: Said::sample(text),
        })
    }

    /// Logs of several parts: with lines of usual length, with a single line for each part, as a
    /// progress writes them, and with thousands for each.
    fn logs() -> [(&'static str, String, usize); 3] {
        let line = |line: usize| format!("{line} {}\n", "测试 passed ".repeat(line % 9));
        let progress = |line| format!("{}\r{line} done\n", "x".repeat(16 * 1024));
        [
            ("lines", (0..3_000).map(line).collect(), 7),
            ("progress", (0..90).map(progress).collect(), 7),
            ("blank lines", format!("{}end", "\n".repeat(40_000)), 200),
        ]
    }

    /// The lines on the screen, and where they are.
    fn show(dialog: &PushDialog, height: usize) -> (Vec<String>, Position) {
        let (lines, position) = PushText::of(dialog, 30).show(height as u16);
        (lines.iter().map(ToString::to_string).collect(), position)
    }

    #[test]
    fn page_by_page_no_line_of_a_long_log_is_missing() {
        for (case, text, height) in logs() {
            let dialog = failed(&text);
            let parts = (0..dialog.parts()).flat_map(|part| part_lines(&dialog, part, 30));
            let all: Vec<String> = parts.map(|line| line.to_string()).collect();
            assert!(dialog.parts() > 2, "{case}");

            let (mut lines, mut position) = show(&dialog, height);
            assert_eq!((position.at, position.of), (0, 100), "{case}");
            let mut from = 0;
            while position.at < position.of {
                assert!(lines == all[from..from + height], "{case}: {from}");
                let before = position.at;
                dialog.scroll.set(dialog.scroll.get() + height as u16);
                (lines, position) = show(&dialog, height);
                assert!(position.at >= before, "{case}: {position:?}");
                from = (from + height).min(all.len() - height);
            }
            assert!(lines == all[all.len() - height..], "{case}");

            // And back, where the first page can be a shorter step.
            while position.at > 0 {
                let scroll = dialog.scroll.get().saturating_sub(height as u16);
                dialog.scroll.set(scroll);
                (lines, position) = show(&dialog, height);
                from = from.saturating_sub(height);
                assert!(lines == all[from..from + height], "{case}: {from}");
            }
            assert_eq!(from, 0, "{case}");
        }
    }

    /// The wheel takes it for an end if the offset is the same after a line as before.
    #[test]
    fn line_by_line_only_the_ends_stop_a_long_log() {
        for (case, text, height) in logs() {
            let dialog = failed(&text);
            // In the middle, where parts come and go at both ends.
            dialog.goes_to.set(Some((1, 2)));
            let (_, middle) = show(&dialog, height);
            assert!((40..60).contains(&middle.at), "{case}: {middle:?}");
            for step in [1, -1] {
                for line in 0..1_000 {
                    let before = dialog.scroll.get();
                    dialog.scroll.set(before.saturating_add_signed(step));
                    let (_, position) = show(&dialog, height);
                    if position.at == if step > 0 { position.of } else { 0 } {
                        break;
                    }
                    assert_ne!(dialog.scroll.get(), before, "{case}: {line} {step}");
                }
            }
        }
    }

    /// In a small window hundreds of pages are between two places of the bar.
    #[test]
    fn taps_on_one_place_of_the_bar_go_on_to_the_next_one() {
        for lines in [400, 9_000] {
            let text: String = (0..lines).map(|line| format!("line {line}\n")).collect();
            let dialog = failed(&text);
            let tap = |at| {
                dialog.goes_to.set(Some((at, 5)));
                let (shown, position) = show(&dialog, 7);
                let line = shown[0].strip_prefix("line ").expect("a line");
                let share = u32::from(position.at) * 100 / u32::from(position.of);
                (line.parse::<u32>().expect("a number"), share)
            };
            let (next, _) = tap(3);
            let (begin, share) = tap(2);
            assert!((38..=40).contains(&share), "{lines}: {share}");
            let mut last = begin;
            for _ in 1..10 {
                let (line, _) = tap(2);
                let step = (next - begin) / 10;
                assert!(
                    (step / 2..=step * 2).contains(&(line - last)),
                    "{lines}: {line}"
                );
                last = line;
            }
            assert!(last < next, "{lines}: {last} {next}");
            assert_eq!(tap(2).0, begin, "{lines}");
        }
    }

    #[test]
    fn only_what_is_near_the_screen_is_kept() {
        let text: String = (0..30_000).map(|line| format!("line {line}\n")).collect();
        let dialog = failed(&text);
        for at in [0, 7, 3, 9, 1] {
            dialog.goes_to.set(Some((at, 9)));
            show(&dialog, 7);
            let kept = dialog.read.borrow().parts.len();
            assert!(kept <= 3, "{kept} of {} parts", dialog.parts());
        }
    }
}
