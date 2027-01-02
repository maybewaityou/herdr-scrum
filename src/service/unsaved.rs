//! Text from the human's editor, or from a form in its place, which is not lost before it is saved.
//!
//! Each thing that is edited has a directory of its own for its file. It is removed once
//! the text is saved. Until then the next edit of the same thing goes on from the file,
//! also if herdr-scrum itself was gone before the editor was.

use std::collections::{BTreeMap, HashMap};
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, TryLockError};
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};
use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::command_path::{CommandPath, command_path};
use super::file_lock::FileLock;
use super::finalize::shell_quote;
use super::sprint_events::file_stem;
use crate::config;
use crate::domain::{Board, Item, JoinedBoard, Sprint};
use crate::process::{self, Running};
use crate::store::{ItemFilter, SprintFilter, Store};
use crate::terminal;

/// Starts each line that herdr-scrum writes above the text. No line needs another one,
/// so whatever the human does to them, nothing of the text is taken for a notice.
const NOTICE: &str = "<!-- herdr-scrum: ";

/// The text was not saved, but it is still there.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{what} was not saved: {problem}\nwhat you wrote is kept in {}", .path.display())]
pub struct Unsaved {
    /// What the human edited, such as the key of an item.
    pub what: String,
    pub problem: String,
    pub path: PathBuf,
}

impl Unsaved {
    /// The path as a shell abbreviates it. A status line has little room.
    pub fn shown_path(&self) -> String {
        below_home(&self.path)
    }
}

/// Where the texts of a board are that are not saved, and the drafts of its forms.
#[derive(Debug, Clone)]
pub struct Texts {
    pub root: PathBuf,
    pub board: Board,
}

impl Texts {
    /// Those about a Joined Board, until its Main Machine has saved them: next to those of the
    /// boards of this computer, `store`. One of these can have the same slug and the same keys, so
    /// they go by what the Hub calls the board. `shown` is the board in its copy.
    pub fn of_joined(store: &Store, joined: &JoinedBoard, shown: &Board) -> Self {
        let root = store.path().map(|path| path.with_file_name("unsaved"));
        Self {
            root: root.unwrap_or_else(config::unsaved_dir),
            board: Board {
                slug: format!("joined-{}", joined.hub_id),
                ..shown.clone()
            },
        }
    }
}

/// The directory and the file for the thing called `name` on this board.
fn place(root: &Path, board: &Board, name: &str) -> (PathBuf, PathBuf) {
    // A restored board may have any name, and the directory is deleted in the end.
    let name = file_stem(name, &['-', '_']);
    let dir = root.join(format!("{}-{name}", file_stem(&board.slug, &['-', '_'])));
    let file = dir.join(format!("{name}.md"));
    (dir, file)
}

/// Where the input of the board's built-in forms is kept until it is submitted or
/// discarded. One file per board, with the drafts by the name of their form.
fn form_drafts_file(root: &Path, board: &Board) -> PathBuf {
    let slug = file_stem(&board.slug, &['-', '_']);
    root.join(format!("{slug}-draft.json"))
}

fn read_form_drafts(root: &Path, board: &Board) -> BTreeMap<String, Value> {
    let path = form_drafts_file(root, board);
    let text = fs::read_to_string(path).ok();
    text.and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn write_form_drafts(
    root: &Path,
    board: &Board,
    drafts: &BTreeMap<String, Value>,
) -> anyhow::Result<()> {
    let path = form_drafts_file(root, board);
    if drafts.is_empty() {
        return match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error).with_context(|| format!("delete {}", path.display())),
        };
    }
    fs::create_dir_all(root).with_context(|| format!("create {}", root.display()))?;
    let text = serde_json::to_string_pretty(drafts)?;
    replace(&path, &text)
}

/// The draft of the form called `name` on this board, if there is one.
pub fn load_form_draft(root: &Path, board: &Board, name: &str) -> Option<Value> {
    read_form_drafts(root, board).remove(name)
}

/// Keep the draft of the form called `name` on this board, in place of an earlier one.
pub fn save_form_draft(root: &Path, board: &Board, name: &str, draft: Value) -> anyhow::Result<()> {
    let mut drafts = read_form_drafts(root, board);
    drafts.insert(name.to_string(), draft);
    write_form_drafts(root, board, &drafts)
}

/// The form called `name` was submitted or discarded, so its draft is gone.
pub fn remove_form_draft(root: &Path, board: &Board, name: &str) -> anyhow::Result<()> {
    let mut drafts = read_form_drafts(root, board);
    if drafts.remove(name).is_some() {
        write_form_drafts(root, board, &drafts)?;
    }
    Ok(())
}

/// The board is gone, and so are the drafts of its forms.
pub fn delete_form_drafts(root: &Path, board: &Board) -> anyhow::Result<()> {
    let path = form_drafts_file(root, board);
    match fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("delete {}", path.display())),
    }
}

/// A text that waits to be edited further.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptText {
    /// Why it was not saved, if that is known.
    pub problem: Option<String>,
    /// Where it is, as a shell abbreviates it.
    pub path: String,
}

/// The texts of these items that are not saved, by the id of the item.
pub fn unsaved_items(root: &Path, board: &Board, items: &[Item]) -> HashMap<i64, KeptText> {
    let kept = items.iter().filter_map(|item| {
        let (dir, file) = place(root, board, &item.key);
        file.exists().then(|| {
            let text = KeptText {
                problem: About::read(&dir).problem,
                path: below_home(&file),
            };
            (item.id, text)
        })
    });
    kept.collect()
}

/// What an edit left that is not saved, as it was written. Nothing is opened or locked for this.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Left {
    /// What the human started from.
    pub before: String,
    pub text: String,
}

/// What is left of the thing called `name`. `None` if there is nothing, or nothing that can be
/// read.
pub(super) fn left_of(root: &Path, board: &Board, name: &str) -> Option<Left> {
    let (dir, file) = place(root, board, name);
    let text = without_notices(fs::read_to_string(file).ok()?);
    let before = About::read(&dir).before;
    Some(Left { before, text })
}

/// What the notes of a Retrospective are called: the name of their text on the board, and
/// what the human reads.
pub fn retro_text(sprint: &Sprint) -> (String, String) {
    let name = format!("retro-{}", sprint.id);
    (name, format!("the retrospective of {}", sprint.name))
}

/// Say why the text called `name` is still not saved, if it is `text`. Somebody else may have gone
/// on with it, or have it open: then that is theirs to say.
pub(super) fn note_problem(root: &Path, board: &Board, name: &str, text: &str, problem: &str) {
    let Some(mut left) = hold_if(root, board, name, text) else {
        return;
    };
    left.about.problem = Some(problem.to_string());
    let _ = left.write_about();
}

/// Delete the text called `name`, if it is `text`, and nobody has it open.
pub(super) fn delete_text(root: &Path, board: &Board, name: &str, text: &str) {
    if let Some(left) = hold_if(root, board, name, text) {
        left.saved();
    }
}

fn hold_if(root: &Path, board: &Board, name: &str, text: &str) -> Option<UnsavedText> {
    let left = left_of(root, board, name)?;
    // It counts as written whatever the item is like.
    let held = UnsavedText::open(root, board, name, name, "").ok()?;
    (left.text == text && held.kept() == Some(text)).then_some(held)
}

/// The text of something on a board that is about to be deleted. Nobody can edit it until
/// this is dropped.
#[derive(Debug)]
pub struct HeldText {
    /// What the human edited, such as the key of an item.
    pub what: String,
    dir: PathBuf,
    /// `None` if nothing was written yet.
    file: Option<PathBuf>,
    _lock: FileLock,
}

impl HeldText {
    /// The path as a shell abbreviates it. `None` if there is nothing to lose.
    pub fn shown_path(&self) -> Option<String> {
        self.file.as_deref().map(below_home)
    }

    pub fn delete(self) -> anyhow::Result<()> {
        let context = || format!("delete {}", self.dir.display());
        fs::remove_dir_all(&self.dir).with_context(context)
    }
}

/// Take hold of the texts of a board, those of archived items included. The others are
/// open in an editor: what these are is the second part.
///
/// The name of a directory does not tell its board: `demo-2-S-1` belongs to `demo-2` and
/// not to `demo`. So this looks for the directory of each thing on the board.
pub(super) fn hold_texts(
    root: &Path,
    store: &Store,
    board: &Board,
) -> anyhow::Result<(Vec<HeldText>, Vec<String>)> {
    let everything = ItemFilter {
        status: None,
        sprint: SprintFilter::All,
        include_archived: true,
    };
    let items = store.list_items(board.id, everything)?.into_iter();
    let items = items.map(|item| (item.key.clone(), item.key));
    let sprints = store.list_sprints(board.id)?;
    let mut held = Vec::new();
    let mut open = Vec::new();
    for (name, what) in items.chain(sprints.iter().map(retro_text)) {
        let (dir, file) = place(root, board, &name);
        let context = || format!("open {}", dir.display());
        let locked = match File::open(&dir) {
            Ok(opened) => FileLock::try_exclusive(opened),
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => return Err(error).with_context(context),
        };
        match locked {
            Ok(lock) => held.push(HeldText {
                what,
                file: file.exists().then_some(file),
                dir,
                _lock: lock,
            }),
            Err(TryLockError::WouldBlock) => open.push(what),
            Err(TryLockError::Error(error)) => return Err(error).with_context(context),
        }
    }
    Ok((held, open))
}

fn below_home(path: &Path) -> String {
    super::boot::below_home(&path.display().to_string(), &config::home_dir())
}

/// What is known about a text besides the text itself.
#[derive(Debug, Default, Serialize, Deserialize)]
struct About {
    /// What the human started from.
    before: String,
    /// Why it was not saved. Missing if herdr-scrum ended before it could tell.
    problem: Option<String>,
}

impl About {
    fn path(dir: &Path) -> PathBuf {
        dir.join("about.json")
    }

    /// Empty if there is nothing to read.
    fn read(dir: &Path) -> Self {
        let about = fs::read(Self::path(dir)).ok();
        let about = about.and_then(|about| serde_json::from_slice(&about).ok());
        about.unwrap_or_default()
    }
}

/// One edit, from opening the editor until the text is saved.
#[derive(Debug)]
pub struct UnsavedText {
    what: String,
    dir: PathBuf,
    file: PathBuf,
    about: About,
    /// What an earlier edit left.
    kept: Option<String>,
    /// The file cannot be read, so it is opened as it is.
    unreadable: bool,
    /// The editor failed and the text is as it was, and so is what is wrong with it.
    problem_stands: bool,
    _lock: FileLock,
}

impl UnsavedText {
    /// Get ready to edit `what`, whose text is `current` at the moment. `name` tells it
    /// from everything else on the board.
    pub fn open(
        root: &Path,
        board: &Board,
        name: &str,
        what: &str,
        current: &str,
    ) -> anyhow::Result<Self> {
        let (dir, file) = place(root, board, name);
        let context = || format!("open {}", dir.display());
        fs::create_dir_all(&dir).with_context(context)?;
        // The editor may put a new file in place of the old one, so the directory is locked.
        let lock = match FileLock::try_exclusive(File::open(&dir).with_context(context)?) {
            Ok(lock) => lock,
            Err(TryLockError::WouldBlock) => {
                bail!("{what} is open in another editor already; finish there first")
            }
            Err(TryLockError::Error(error)) => return Err(error).with_context(context),
        };

        let mut edit = Self {
            what: what.to_string(),
            about: About::read(&dir),
            file,
            dir,
            kept: None,
            unreadable: false,
            problem_stands: false,
            _lock: lock,
        };
        match edit.read() {
            Ok(text) if edit.is_written(&text, current) => edit.kept = Some(text),
            Err(error) if error.kind() != ErrorKind::NotFound => edit.unreadable = true,
            _ => {
                edit.about = About {
                    before: current.to_string(),
                    problem: None,
                }
            }
        }
        Ok(edit)
    }

    /// What an earlier edit left, for this one to go on from.
    pub fn kept(&self) -> Option<&str> {
        self.kept.as_deref()
    }

    /// What the human started from, which may have changed since.
    pub fn before(&self) -> &str {
        &self.about.before
    }

    /// Whether there is a file that nobody can read here, so that nothing may take its place.
    pub(super) fn is_unreadable(&self) -> bool {
        self.unreadable
    }

    pub fn path(&self) -> &Path {
        &self.file
    }

    /// Put a `text` into the file that the human has written elsewhere than in an editor. They
    /// started from `before`. Returns it as it is there.
    pub(super) fn write(&mut self, before: &str, text: &str) -> anyhow::Result<String> {
        self.about = About {
            before: before.to_string(),
            problem: None,
        };
        self.write_about()?;
        replace(&self.file, text)?;
        Ok(self.read()?)
    }

    /// Let the human edit `text`. If that is what an earlier edit left, it says so above
    /// the text, followed by `remark`.
    pub fn edit(
        &mut self,
        editor: &str,
        text: &str,
        remark: Option<&str>,
    ) -> anyhow::Result<String> {
        if !self.unreadable {
            let mut content = String::new();
            if self.kept.take().is_some() {
                let what = &self.what;
                let why = match &self.about.problem {
                    Some(problem) => format!("{what} was not saved: {problem}"),
                    None => format!("the last edit of {what} ended before it was saved"),
                };
                let advice = "This is what you wrote. To discard it, empty the file.";
                for line in why.lines().chain([advice]).chain(remark) {
                    content.push_str(&format!("{NOTICE}{line} -->\n"));
                }
                content.push('\n');
            }
            content.push_str(text);
            self.write_about()?;
            replace(&self.file, &content)?;
        }
        let ended = run_editor(editor, &self.file);
        let edited = self.read();
        self.problem_stands =
            ended.is_err() && matches!(&edited, Ok(now) if now.trim() == text.trim());
        ended?;
        self.unreadable = false;
        Ok(edited?)
    }

    /// The text is complete, but whoever saves it has not said yet that they have. Until then it
    /// stays where it is. Returns it as it is there.
    pub(super) fn leave(mut self) -> anyhow::Result<String> {
        let text = self.read()?;
        // Without the notice from before, which is not true any more.
        replace(&self.file, &text)?;
        self.about.problem = None;
        self.write_about()?;
        Ok(text)
    }

    /// The text is where it belongs.
    pub fn saved(self) {
        // If this fails, the next edit finds out that nothing in the file is new.
        let _ = fs::remove_dir_all(&self.dir);
    }

    /// The text cannot be saved, or not yet. Returns an [`Unsaved`], or `problem` itself
    /// if the human wrote nothing that could get lost.
    pub fn keep(mut self, current: &str, problem: anyhow::Error) -> anyhow::Error {
        match self.read() {
            Ok(text) if self.is_written(&text, current) => {
                // Best effort: the text is there, only with the notice from before.
                let _ = replace(&self.file, &text);
            }
            Err(error) if error.kind() != ErrorKind::NotFound => {}
            // The editor may still go on.
            _ if terminal::is_gone() => return problem,
            _ => {
                self.saved();
                return problem;
            }
        }
        let problem = format!("{problem:#}");
        if self.about.problem.is_none() || !self.problem_stands {
            self.about.problem = Some(problem.clone());
        }
        let _ = self.write_about();
        anyhow::Error::new(Unsaved {
            what: self.what,
            problem,
            path: self.file,
        })
    }

    /// Whether the human has written something that is not saved.
    fn is_written(&self, text: &str, current: &str) -> bool {
        let text = text.trim();
        !text.is_empty() && text != current.trim() && text != self.about.before.trim()
    }

    /// The file without the lines that herdr-scrum wrote above the text.
    fn read(&self) -> std::io::Result<String> {
        let content = fs::read_to_string(&self.file).map_err(|error| {
            let path = self.file.display();
            std::io::Error::new(error.kind(), format!("cannot read {path}: {error}"))
        })?;
        Ok(without_notices(content))
    }

    fn write_about(&self) -> anyhow::Result<()> {
        replace(
            &About::path(&self.dir),
            &serde_json::to_string(&self.about)?,
        )
    }
}

fn without_notices(content: String) -> String {
    if !content.contains(NOTICE) {
        return content;
    }
    let lines = content.split_inclusive('\n');
    let text: String = lines.filter(|line| !line.starts_with(NOTICE)).collect();
    text.trim_start_matches(['\r', '\n']).to_string()
}

/// Write a file as a whole or not at all: it may hold the only copy of a text.
fn replace(path: &Path, content: &str) -> anyhow::Result<()> {
    let new = path.with_extension("new");
    fs::write(&new, content)
        .and_then(|()| fs::rename(&new, path))
        .with_context(|| format!("write {}", path.display()))
}

/// A text as the editor left it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditedText {
    pub text: String,
    /// Why the editor failed. The human may not have finished then.
    pub failure: Option<String>,
}

/// Let the human edit a text that belongs to a form on the board, which keeps it. `meanwhile` is as
/// for [`run_editor_beside`].
pub fn edit_text_interactive(
    initial: &str,
    meanwhile: &mut dyn FnMut(),
) -> anyhow::Result<EditedText> {
    edit_text(&std::env::temp_dir(), &editor_command(), initial, meanwhile)
}

fn edit_text(
    dir: &Path,
    editor: &str,
    initial: &str,
    meanwhile: &mut dyn FnMut(),
) -> anyhow::Result<EditedText> {
    let path = dir.join(format!("herdr-scrum-text-{}.md", std::process::id()));
    fs::write(&path, initial).with_context(|| format!("write {}", path.display()))?;
    let ended = run_editor_beside(editor, &path, meanwhile);
    // If this fails, the file is all there is, so it stays.
    let text = fs::read_to_string(&path)
        .with_context(|| format!("cannot read what you wrote in {}", path.display()))?;
    // Without the terminal, the form that this is for is gone, and the editor may still go on.
    if !terminal::is_gone() {
        let _ = fs::remove_file(&path);
    }
    match ended {
        Err(error) if text.trim() == initial.trim() => Err(error),
        ended => Ok(EditedText {
            text: text.trim().to_string(),
            failure: ended.err().map(|error| format!("{error:#}")),
        }),
    }
}

/// Whichever is installed opens a text if no variable names an editor, the first one first.
const EDITORS: [&str; 3] = ["nvim", "vim", "vi"];

/// What runs if none of them is. What `sh` says about it names a program that the human can
/// install.
const NO_EDITOR: &str = "vi";

/// What opens the human's editor, as a command for `sh`. A variable that is empty counts as
/// not set.
pub fn editor_command() -> String {
    editor_of_variables(|name| std::env::var(name).ok()).unwrap_or_else(|| {
        let own = std::env::var_os("PATH").unwrap_or_default();
        installed_editor(command_path(), &own)
    })
}

/// What the human knows that editor by: the command as they have set it, or the name of the
/// program that is installed.
pub fn editor_name() -> String {
    let command = editor_of_variables(|name| std::env::var(name).ok());
    command.map_or_else(
        || {
            let own = std::env::var_os("PATH").unwrap_or_default();
            name_of_installed(command_path(), &own).to_string()
        },
        |command| command.trim().to_string(),
    )
}

fn editor_of_variables(variable: impl Fn(&str) -> Option<String>) -> Option<String> {
    ["VISUAL", "EDITOR"]
        .into_iter()
        .filter_map(variable)
        .find(|command| !command.trim().is_empty())
}

/// The first of [`EDITORS`] in the `PATH` of the user's shell, or else in `own`, that of
/// this process. An editor that only the shell finds also gets the `PATH` from there, for
/// the programs that its plugins run.
fn installed_editor(path: &CommandPath, own: &OsStr) -> String {
    let quoted = |text: &OsStr| shell_quote(&text.to_string_lossy());
    match (find_installed(path, own), path_of_shell(path)) {
        (Some((_, file)), Some(path)) => {
            format!("PATH={} {}", quoted(path), quoted(file.as_os_str()))
        }
        (Some((_, file)), None) => quoted(file.as_os_str()),
        (None, _) => NO_EDITOR.to_string(),
    }
}

/// The name of the program that [`installed_editor`] opens.
fn name_of_installed(path: &CommandPath, own: &OsStr) -> &'static str {
    find_installed(path, own).map_or(NO_EDITOR, |(name, _)| name)
}

/// The first of [`EDITORS`] that is installed, and its file.
fn find_installed(path: &CommandPath, own: &OsStr) -> Option<(&'static str, PathBuf)> {
    let dirs = path_of_shell(path).map_or(own, OsString::as_os_str);
    let is_program = |file: &PathBuf| {
        fs::metadata(file).is_ok_and(|it| it.is_file() && it.permissions().mode() & 0o111 != 0)
    };
    EDITORS.into_iter().find_map(|name| {
        let mut files = std::env::split_paths(dirs).map(|dir| dir.join(name));
        files.find(is_program).map(|file| (name, file))
    })
}

fn path_of_shell(path: &CommandPath) -> Option<&OsString> {
    match path {
        CommandPath::OfShell(path) => Some(path),
        CommandPath::Own | CommandPath::Unknown(_) => None,
    }
}

/// Open `path` in the editor and wait until the human is done.
pub fn run_editor(editor: &str, path: &Path) -> anyhow::Result<()> {
    run_editor_beside(editor, path, &mut || {})
}

/// The same. About four times a second, it calls `meanwhile` for what cannot wait until the human is
/// done. That has to be quick, and no thread that it starts may go on after the editor: see
/// [`terminal::with_usual_sigtstp`].
fn run_editor_beside(editor: &str, path: &Path, meanwhile: &mut dyn FnMut()) -> anyhow::Result<()> {
    let status = Running::spawn(
        Command::new("sh")
            .arg("-c")
            // Some shells are replaced by the editor, others wait for it. With the trap, those
            // go on waiting after a signal that is for the editor.
            .arg(format!("trap : HUP\n{editor} \"$1\""))
            .arg("sh")
            .arg(path),
    )
    .and_then(|mut running| {
        terminal::with_usual_sigtstp(|| wait_for_editor(&mut running, meanwhile))
    })
    .with_context(|| format!("run editor: {editor}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(anyhow!("editor exited with {status}"))
    }
}

/// Nobody can use the editor any more once the terminal is gone. Not every editor notices that,
/// and the system may only have told this process, because it was the first one there.
fn wait_for_editor(
    editor: &mut Running,
    meanwhile: &mut dyn FnMut(),
) -> std::io::Result<ExitStatus> {
    loop {
        if let Some(status) = editor.wait_for(Duration::from_millis(250))? {
            return Ok(status);
        }
        if terminal::is_gone() {
            break;
        }
        meanwhile();
    }
    process::hang_up_own_group();
    // Some save the text first. One that goes on all the same, for example because it has a
    // window of its own, can still do so: its file stays.
    let ended = editor.wait_for(editor_grace())?;
    ended.ok_or_else(|| std::io::Error::other("it goes on without its terminal"))
}

/// How long an editor that ignores the hangup still has to save what it wrote after the terminal
/// is gone. Tests of a debug build can make it shorter with
/// `HERDR_SCRUM_TEST_EDITOR_GRACE_MS`, so that they do not wait three seconds for one that never
/// ends; a release build ignores the setting.
fn editor_grace() -> Duration {
    crate::domain::test_setting("HERDR_SCRUM_TEST_EDITOR_GRACE_MS", EDITOR_GRACE)
}

const EDITOR_GRACE: Duration = Duration::from_secs(3);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{ItemKind, NewItem};
    use crate::test_fake::write_fake;

    fn board() -> Board {
        let mut store = Store::open_in_memory().expect("store");
        store.get_or_create_board("demo", "Demo", None).unwrap()
    }

    fn open(root: &Path, current: &str) -> anyhow::Result<UnsavedText> {
        UnsavedText::open(root, &board(), "S-1", "S-1", current)
    }

    fn new_item(title: &str) -> NewItem {
        NewItem {
            kind: ItemKind::Task,
            title: title.to_string(),
            description: None,
            acceptance: None,
            priority: 3,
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

    fn left_in(root: &Path) -> usize {
        fs::read_dir(root).expect("read dir").count()
    }

    #[test]
    fn an_empty_variable_names_no_editor() {
        for (visual, editor, expected) in [
            (None, None, None),
            (Some(""), Some(" "), None),
            (Some(""), Some("nano"), Some("nano")),
            (Some("code --wait"), Some("nano"), Some("code --wait")),
            (None, Some("nano"), Some("nano")),
        ] {
            let command = editor_of_variables(|name| {
                let value = if name == "VISUAL" { visual } else { editor };
                value.map(str::to_string)
            });
            assert_eq!(command.as_deref(), expected, "{visual:?} {editor:?}");
        }
    }

    #[test]
    fn without_a_variable_the_first_editor_that_is_installed_opens() {
        let root = tempfile::tempdir().expect("tempdir");
        // It has to work with a blank in it.
        let dirs = ["first dir", "second"].map(|name| root.path().join(name));
        dirs.iter()
            .for_each(|dir| fs::create_dir(dir).expect("mkdir"));
        let path = std::env::join_paths(&dirs).expect("a PATH");
        let install = |file: PathBuf| {
            let script = "#!/bin/sh\nprintf '%s in %s' \"${0##*/}\" \"$PATH\" > \"$1\"\n";
            write_fake(&file, script);
        };
        let opened = |path: &CommandPath, own: &OsStr| {
            let editor = installed_editor(path, own);
            edit_text(root.path(), &editor, "old", &mut || {}).map(|edited| edited.text)
        };
        let own = std::env::var("PATH").expect("the PATH of the tests");

        assert_eq!(installed_editor(&CommandPath::Own, &path), "vi");
        assert_eq!(name_of_installed(&CommandPath::Own, &path), "vi");
        // Neither a directory nor a file that nobody can run is an editor.
        fs::create_dir(dirs[0].join("nvim")).expect("mkdir");
        fs::write(dirs[0].join("vim"), "").expect("write");
        for (dir, name) in [(0, "vi"), (1, "vim"), (1, "nvim")] {
            install(dirs[dir].join(name));
            let text = opened(&CommandPath::Own, &path).expect("edited");
            assert_eq!(text, format!("{name} in {own}"));
            assert_eq!(name_of_installed(&CommandPath::Own, &path), name);
        }

        // Herdr has not got the PATH that the user has in a terminal.
        let of_shell = CommandPath::OfShell(path.clone());
        let text = opened(&of_shell, OsStr::new("/nowhere")).expect("edited");
        assert_eq!(text, format!("nvim in {}", path.display()));
        assert_eq!(name_of_installed(&of_shell, OsStr::new("/nowhere")), "nvim");
        let unknown = CommandPath::Unknown("no shell".to_string());
        let text = opened(&unknown, &path).expect("edited");
        assert_eq!(text, format!("nvim in {own}"));
    }

    #[test]
    fn a_text_is_kept_until_it_is_saved() {
        let root = tempfile::tempdir().expect("tempdir");
        let mut edit = open(root.path(), "old").unwrap();
        assert_eq!(edit.kept(), None);
        let text = edit.edit("printf new >", "old", None).unwrap();
        assert_eq!(text, "new");
        let error = edit.keep("old", anyhow!("disk full"));
        let unsaved: &Unsaved = error.downcast_ref().expect("unsaved");
        assert_eq!(unsaved.problem, "disk full");
        assert_eq!(fs::read_to_string(&unsaved.path).unwrap(), "new");

        // The next edit says why above the text, and gives back only the text.
        let mut edit = open(root.path(), "old").unwrap();
        assert_eq!(edit.kept(), Some("new"));
        let seen = root.path().join("seen");
        let editor = format!("cp \"$1\" '{}'; printf ' and more' >>", seen.display());
        let text = edit.edit(&editor, "new", Some("Mind the gap.")).unwrap();
        assert_eq!(text, "new and more");
        assert_eq!(
            fs::read_to_string(&seen).unwrap(),
            "<!-- herdr-scrum: S-1 was not saved: disk full -->\n\
             <!-- herdr-scrum: This is what you wrote. To discard it, empty the file. -->\n\
             <!-- herdr-scrum: Mind the gap. -->\n\nnew"
        );
        fs::remove_file(seen).unwrap();
        edit.saved();
        assert_eq!(left_in(root.path()), 0);
    }

    /// Whoever saves it has not answered yet, or has said no.
    #[test]
    fn a_text_that_is_on_its_way_stays_until_it_is_saved_as_it_was_sent() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (root, board) = (temp.path(), board());
        let left = || left_of(root, &board, "S-1");
        assert_eq!(left(), None);
        let mut text = open(root, "before").expect("open");
        text.edit("printf mine >", "before", None).expect("edit");
        assert_eq!(text.leave().expect("leave"), "mine");
        let expected = Left {
            before: "before".to_string(),
            text: "mine".to_string(),
        };
        assert_eq!(left().as_ref(), Some(&expected));

        // What is said about another text is not about this one.
        let problem = || open(root, "now").expect("open").about.problem.clone();
        note_problem(root, &board, "S-1", "yours", "too late");
        assert_eq!(problem(), None);
        note_problem(root, &board, "S-1", "mine", "offline");
        assert_eq!(problem().as_deref(), Some("offline"));
        assert_eq!(left().as_ref(), Some(&expected));
        // The next attempt is another one.
        let again = open(root, "now").expect("open");
        assert_eq!(again.leave().expect("leave"), "mine");
        assert_eq!(problem(), None);

        delete_text(root, &board, "S-1", "yours");
        let is_open = open(root, "now").expect("open");
        delete_text(root, &board, "S-1", "mine");
        note_problem(root, &board, "S-1", "mine", "offline");
        drop(is_open);
        assert_eq!(problem(), None);
        assert_eq!(left().as_ref(), Some(&expected));
        delete_text(root, &board, "S-1", "mine");
        assert_eq!(left(), None);
    }

    /// A board of this computer can have the same slug, and items with the same keys.
    #[test]
    fn the_texts_of_a_joined_board_are_not_those_of_a_board_here() {
        let temp = tempfile::tempdir().expect("tempdir");
        let store = Store::open(&temp.path().join("scrum.db")).expect("open");
        let joined = JoinedBoard {
            board_id: 1,
            hub_id: "brd_1".to_string(),
            slug: "demo".to_string(),
            main_machine_id: "mch_1".to_string(),
            main_machine: "mac".to_string(),
        };
        let shown = board();
        let texts = Texts::of_joined(&store, &joined, &shown);
        assert_eq!(texts.root, temp.path().join("unsaved"));
        assert_eq!(texts.board.id, shown.id);
        let (there, _) = place(&texts.root, &texts.board, "S-1");
        assert_ne!(there, place(&texts.root, &shown, "S-1").0);
    }

    #[test]
    fn the_board_finds_the_text_of_an_item() {
        let root = tempfile::tempdir().expect("tempdir");
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", None).unwrap();
        for title in ["first", "second"] {
            store.create_item(board.id, &new_item(title), None).unwrap();
        }
        let items: Vec<Item> = ["S-1", "S-2"]
            .map(|key| store.get_item(board.id, key).unwrap().unwrap())
            .into();

        let mut edit = open(root.path(), "old").unwrap();
        edit.edit("printf new >", "old", None).unwrap();
        let path = edit.path().display().to_string();
        let kept = |problem: Option<&str>| {
            let text = KeptText {
                problem: problem.map(str::to_string),
                path: path.clone(),
            };
            HashMap::from([(items[0].id, text)])
        };
        let found = || unsaved_items(root.path(), &board, &items);
        assert_eq!(found(), kept(None));
        edit.keep("old", anyhow!("disk full"));
        assert_eq!(found(), kept(Some("disk full")));
        open(root.path(), "old").unwrap().saved();
        assert!(found().is_empty());
    }

    #[test]
    fn a_board_has_the_texts_of_its_items_and_sprints_and_no_others() {
        let root = tempfile::tempdir().expect("tempdir");
        let mut store = Store::open_in_memory().expect("store");
        let boards = ["demo", "demo-2"].map(|slug| {
            let board = store.get_or_create_board(slug, slug, None).unwrap();
            for title in ["first", "second", "third"] {
                store
                    .create_item(board.id, &new_item(title), None)
                    .expect("item");
            }
            let sprint = store.start_sprint(board.id, "s1", 7, None).expect("sprint");
            (board, sprint)
        });
        let demo = &boards[0].0;
        store.archive_item(demo.id, "S-2").expect("archive");
        let write = |board: &Board, name: &str, editor: &str| {
            let mut edit = UnsavedText::open(root.path(), board, name, name, "old").unwrap();
            let _ = edit.edit(editor, "old", None);
            edit
        };
        for (board, sprint) in &boards {
            for name in ["S-1", "S-2", &retro_text(sprint).0] {
                drop(write(board, name, "printf new >"));
            }
        }
        // Nothing is written there yet, and this one is no more on the board.
        fs::create_dir(root.path().join("demo-S-3")).expect("mkdir");
        drop(write(demo, "S-9", "printf new >"));

        let (held, open) = hold_texts(root.path(), &store, demo).expect("texts");
        assert_eq!(open, [""; 0]);
        let found: Vec<_> = held
            .iter()
            .map(|text| (text.what.as_str(), text.shown_path().is_some()))
            .collect();
        let expected = [
            ("S-1", true),
            ("S-2", true),
            ("S-3", false),
            ("the retrospective of s1", true),
        ];
        assert_eq!(found, expected);
        // Nobody can go on with them now.
        assert!(UnsavedText::open(root.path(), demo, "S-1", "S-1", "old").is_err());
        assert_eq!(left_in(root.path()), 8);
        for text in held {
            text.delete().expect("delete");
        }
        // Those of the other board, and the one of nobody.
        assert_eq!(left_in(root.path()), 4);

        let edit = write(&boards[1].0, "S-1", "true");
        let (held, open) = hold_texts(root.path(), &store, &boards[1].0).expect("texts");
        assert_eq!((held.len(), open), (2, vec!["S-1".to_string()]));
        drop((held, edit));
        let (held, open) = hold_texts(root.path(), &store, &boards[1].0).expect("texts");
        assert_eq!((held.len(), open.len()), (3, 0));
    }

    #[test]
    fn nothing_is_kept_of_an_edit_that_wrote_nothing() {
        let root = tempfile::tempdir().expect("tempdir");
        for editor in ["false", ": >", "rm", "/nonexistent/editor"] {
            let mut edit = open(root.path(), "old").unwrap();
            let problem = match edit.edit(editor, "old", None) {
                Ok(_) => anyhow!("empty"),
                Err(problem) => problem,
            };
            let error = edit.keep("old", problem);
            assert!(!error.is::<Unsaved>(), "{editor}: {error}");
            assert_eq!(left_in(root.path()), 0, "{editor}");
        }
    }

    #[test]
    fn a_failing_editor_does_not_hide_what_is_wrong_with_the_text() {
        let root = tempfile::tempdir().expect("tempdir");
        let mut edit = open(root.path(), "old").unwrap();
        edit.edit("printf new >", "old", None).unwrap();
        edit.keep("old", anyhow!("priority is wrong"));

        for (editor, reason) in [
            ("false", "priority is wrong"),
            ("f() { printf newer > \"$1\"; false; }; f", "editor exited"),
        ] {
            let mut edit = open(root.path(), "old").unwrap();
            let text = edit.kept().expect("kept").to_string();
            let problem = edit.edit(editor, &text, None).unwrap_err();
            let error = edit.keep("old", problem);
            assert!(error.to_string().contains("editor exited"), "{error}");
            let edit = open(root.path(), "old").unwrap();
            let noted = edit.about.problem.as_deref().unwrap();
            assert!(noted.contains(reason), "{editor}: {noted}");
        }
    }

    #[test]
    fn a_text_survives_the_end_of_herdr_scrum() {
        let root = tempfile::tempdir().expect("tempdir");
        for (written, kept) in [("new", Some("new")), ("old", None)] {
            let mut edit = open(root.path(), "old").unwrap();
            edit.edit(&format!("printf {written} >"), "old", None)
                .unwrap();
            drop(edit);
            // Whether the item has changed or not, only what was written counts.
            for current in ["old", "changed"] {
                let edit = open(root.path(), current).unwrap();
                assert_eq!(edit.kept(), kept, "{written}, {current}");
            }
        }
    }

    #[test]
    fn a_file_in_another_encoding_is_left_as_it_is() {
        let root = tempfile::tempdir().expect("tempdir");
        let mut edit = open(root.path(), "old").unwrap();
        let problem = edit.edit("printf '\\304\\343' >", "old", None).unwrap_err();
        let error = edit.keep("old", problem);
        let path = &error.downcast_ref::<Unsaved>().expect("unsaved").path;
        assert_eq!(fs::read(path).unwrap(), [0o304, 0o343]);

        // The editor gets the same file again, not an empty one.
        let mut edit = open(root.path(), "old").unwrap();
        let text = edit
            .edit(
                "f() { test -s \"$1\" && printf ok > \"$1\"; }; f",
                "old",
                None,
            )
            .unwrap();
        assert_eq!(text, "ok");
    }

    #[test]
    fn one_text_is_open_in_one_editor_at_a_time() {
        let root = tempfile::tempdir().expect("tempdir");
        let first = open(root.path(), "old").unwrap();
        let error = open(root.path(), "old").unwrap_err();
        assert!(error.to_string().contains("another editor"), "{error}");
        first.saved();
        open(root.path(), "old").expect("free again");
    }

    #[test]
    fn a_board_name_leads_nowhere_else() {
        let root = tempfile::tempdir().expect("tempdir");
        let board = Board {
            slug: "../../other".to_string(),
            ..board()
        };
        let edit = UnsavedText::open(root.path(), &board, "../S-1", "S-1", "old").unwrap();
        assert_eq!(edit.path().parent().unwrap().parent(), Some(root.path()));
    }

    #[test]
    fn a_text_for_a_form_comes_back_even_if_the_editor_fails() {
        let dir = tempfile::tempdir().expect("tempdir");
        let edit = |editor: &str| edit_text(dir.path(), editor, "old", &mut || {});

        let edited = edit("printf new >").unwrap();
        assert_eq!((edited.text.as_str(), edited.failure), ("new", None));
        let edited = edit("f() { printf new > \"$1\"; exit 3; }; f").unwrap();
        assert_eq!(edited.text, "new");
        assert!(edited.failure.unwrap().contains("exit status: 3"));
        assert!(edit("false").is_err(), "nothing was written");
        assert_eq!(left_in(dir.path()), 0);

        let error = edit("printf '\\304\\343' >").unwrap_err();
        let path = dir.path().display().to_string();
        assert!(error.to_string().contains(&path), "{error}");
        assert_eq!(left_in(dir.path()), 1);
    }

    #[test]
    fn there_is_a_moment_for_other_work_while_the_human_edits_a_text() {
        let dir = tempfile::tempdir().expect("tempdir");
        let sign = tempfile::tempdir().expect("tempdir");
        let go = sign.path().join("go");
        // It is done once it sees the file, and gives up after 5 seconds.
        let wait = "n=0; until [ -e \"$0\" ]; do n=$((n + 1)); [ $n = 500 ] && exit 1; sleep 0.01; \
                    done; printf new > \"$1\"";
        let editor = format!("sh -c '{wait}' '{}'", go.display());
        let edited = edit_text(dir.path(), &editor, "old", &mut || {
            fs::write(&go, "").expect("write");
        });
        assert_eq!(edited.expect("the editor ends").text, "new");
    }
}
