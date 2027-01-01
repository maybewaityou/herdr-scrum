//! What a checkout has where Git is about to write, so that it can be put back if Git fails in
//! the middle.
//!
//! To look at the files costs next to nothing, and most of the time that is all. Their content
//! is in the old commit, from where Git writes it once more if it comes to that.

use std::cell::LazyCell;
use std::collections::{BTreeSet, HashSet};
use std::ffi::OsStr;
use std::fs::{self, File, Metadata};
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::{Path, PathBuf};

/// The name of a directory, see [`OldFiles::look`].
pub(super) const WRITTEN: &str = "written";

/// A date as the disk has it: seconds, and nanoseconds.
type Date = (i64, i64);

/// The files of one checkout that Git is about to replace, remove or add.
#[derive(Debug)]
pub(super) struct OldFiles<'a> {
    checkout: &'a Path,
    /// A temporary one, where [`WRITTEN`] is.
    directory: &'a Path,
    /// Relative to the checkout, as all paths here.
    places: Vec<Place<'a>>,
    /// Those that Git makes on the way.
    new_directories: BTreeSet<&'a Path>,
}

#[derive(Debug)]
struct Place<'a> {
    path: &'a Path,
    /// Whether only the new commit has it.
    is_added: bool,
    before: Found,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Found {
    Nothing,
    Directory,
    File(Identity),
}

/// Tells a file from any other that is there later, and also whether it was changed: where it
/// is on the disk, its size and its two dates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Identity {
    file: (u64, u64),
    size: u64,
    dates: [Date; 2],
}

impl Identity {
    fn of(found: &Metadata) -> Self {
        Self {
            file: (found.dev(), found.ino()),
            size: found.size(),
            dates: [
                (found.mtime(), found.mtime_nsec()),
                (found.ctime(), found.ctime_nsec()),
            ],
        }
    }
}

/// The one of a file that an earlier process has seen, which has not kept more than that. It is
/// that of no other file, so what tells is only the content, see [`OldFiles::is_new`]. If that
/// takes an old file for a new one, the same content comes back.
const NOT_KEPT: Identity = Identity {
    file: (0, 0),
    size: 0,
    dates: [(0, 0); 2],
};

/// What [`OldFiles::look`] has found, for a process that has to put it back later.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Seen {
    places: Vec<(PathBuf, bool, Found)>,
    new_directories: Vec<PathBuf>,
}

/// How the entries of [`OldFiles::entries`] begin. The second one is for a file that only the new
/// commit has, and [`Found::name`] follows after the first two.
const CHANGED: &[u8] = b"changed, was ";
const ADDED: &[u8] = b"added, was ";
const NEW_DIRECTORY: &[u8] = b"new directory: ";

impl Found {
    fn name(self) -> &'static [u8] {
        match self {
            Self::Nothing => b"nothing: ",
            Self::Directory => b"directory: ",
            Self::File(_) => b"file: ",
        }
    }
}

impl Seen {
    /// `None` if one of the entries is not from [`OldFiles::entries`].
    pub fn from_entries<'a>(entries: impl Iterator<Item = &'a [u8]>) -> Option<Self> {
        let path = |path: &[u8]| PathBuf::from(OsStr::from_bytes(path));
        let mut seen = Self {
            places: Vec::new(),
            new_directories: Vec::new(),
        };
        for entry in entries {
            if let Some(directory) = entry.strip_prefix(NEW_DIRECTORY) {
                seen.new_directories.push(path(directory));
                continue;
            }
            let (is_added, entry) = match entry.strip_prefix(ADDED) {
                Some(entry) => (true, entry),
                None => (false, entry.strip_prefix(CHANGED)?),
            };
            let mut found = [Found::Nothing, Found::Directory, Found::File(NOT_KEPT)].into_iter();
            let (before, file) =
                found.find_map(|before| Some((before, entry.strip_prefix(before.name())?)))?;
            seen.places.push((path(file), is_added, before));
        }
        Some(seen)
    }

    pub fn paths(&self) -> Vec<PathBuf> {
        let paths = self.places.iter().map(|(path, ..)| path.clone());
        paths.collect()
    }
}

/// What is known about an attempt whose process was killed.
#[derive(Debug)]
pub(super) struct Interruption<'a> {
    /// The last moment at which it is known to have been at it.
    pub alive_at: Date,
    /// Whether Git had written all files.
    pub has_finished: bool,
    /// When that was, if it is known. Git goes on if only the attempt is killed.
    pub finished_at: Option<Date>,
    /// What [`OldFiles::lost`] has already said about it: `to_git`.
    pub lost: &'a HashSet<PathBuf>,
    /// The files that somebody has put back since then, see [`OldFiles::put_back`].
    pub back: &'a HashSet<PathBuf>,
}

/// The files that are gone or empty after an [`Interruption`].
#[derive(Debug, Default)]
pub(super) struct Lost {
    /// Git has certainly done that.
    pub to_git: Vec<PathBuf>,
    /// The human may have done it, after that.
    pub to_human: HashSet<PathBuf>,
}

/// How it went to put everything back.
#[derive(Debug, Default)]
pub(super) struct PutBack {
    /// Whether there was anything to put back.
    pub has_changed: bool,
    /// What could not be put back.
    pub left: Vec<PathBuf>,
}

impl PutBack {
    fn note(&mut self, path: &Path, outcome: io::Result<()>) {
        self.has_changed = true;
        if outcome.is_err() {
            self.left.push(path.to_path_buf());
        }
    }
}

/// An old file that is not there any more.
struct Missing<'a> {
    path: &'a Path,
    /// What Git has written there, if it has got that far.
    instead: Option<Identity>,
}

impl<'a> OldFiles<'a> {
    /// `changed` are the paths that the old commit has and that are different or gone in the
    /// new one, and `added` those that only the new one has.
    ///
    /// Once it comes to putting them back, `directory` has to have a directory [`WRITTEN`] with
    /// the files of the new commit, exactly as Git writes them: they tell what is from Git and
    /// what from the human.
    pub fn look(
        checkout: &'a Path,
        (changed, added): (&'a [PathBuf], &'a [PathBuf]),
        directory: &'a Path,
    ) -> Self {
        let mut new_directories = BTreeSet::new();
        let mut places = Vec::new();
        let paths = changed.iter().map(|path| (path, false));
        for (path, is_added) in paths.chain(added.iter().map(|path| (path, true))) {
            let path = path.as_path();
            let before = find(checkout, path).unwrap_or(Found::Nothing);
            if before == Found::Nothing {
                let parents = path.ancestors().skip(1);
                // The last one is the checkout itself.
                new_directories.extend(parents.take_while(|it| !is_directory(&checkout.join(it))));
            }
            places.push(Place {
                path,
                is_added,
                before,
            });
        }
        Self {
            checkout,
            directory,
            places,
            new_directories,
        }
    }

    /// What an earlier process has found, which was killed after that. For `directory`, see
    /// [`Self::look`].
    pub fn seen(checkout: &'a Path, seen: &'a Seen, directory: &'a Path) -> Self {
        let places = seen.places.iter().map(|(path, is_added, before)| Place {
            path,
            is_added: *is_added,
            before: *before,
        });
        Self {
            checkout,
            directory,
            places: places.collect(),
            new_directories: seen.new_directories.iter().map(PathBuf::as_path).collect(),
        }
    }

    /// The same for a file, see [`Seen::from_entries`]. No entry contains a zero.
    pub fn entries(&self) -> Vec<Vec<u8>> {
        let mut entries = Vec::new();
        for place in &self.places {
            let begin = if place.is_added { ADDED } else { CHANGED };
            let path = place.path.as_os_str().as_bytes();
            entries.push([begin, place.before.name(), path].concat());
        }
        for directory in &self.new_directories {
            entries.push([NEW_DIRECTORY, directory.as_os_str().as_bytes()].concat());
        }
        entries
    }

    /// Which files are gone or empty, and who has done that. Git removes all files that the new
    /// commit has not, and then replaces the others one by one: it removes the old one and
    /// writes the new one. If it is killed in between, the file is gone or empty, as if the human
    /// had deleted it.
    ///
    /// So this goes by the dates: as long as the attempt was alive, nobody had reason to care
    /// for the files. If the directory of a file that is gone was changed later, the human may
    /// have deleted it. An empty file can also be all that the new commit has there.
    ///
    /// The dates say nothing any more about a file that was put back after that, and is gone or
    /// empty once more: Git was not at it again.
    pub fn lost(&self, interruption: &Interruption<'_>) -> Lost {
        let Interruption {
            alive_at,
            has_finished,
            finished_at,
            lost: known,
            back,
        } = interruption;
        // It takes reading some files to tell, and most of the time nothing is gone.
        // On some disks, `A` is there before Git writes it, if there was an `a`.
        let was_written = |it: &Place<'_>| {
            !(it.is_added && it.before != Found::Nothing) && self.is_complete(it.path)
        };
        let has_removed_all =
            LazyCell::new(|| *has_finished || self.places.iter().any(was_written));
        let mut lost = Lost::default();
        for Place {
            path,
            is_added,
            before,
        } in &self.places
        {
            let was_there = !is_added && matches!(before, Found::File(_));
            let new = self.directory.join(WRITTEN).join(path).symlink_metadata();
            let is_from_git = match find(self.checkout, path) {
                Some(Found::File(now)) => {
                    let Some(new) = new.ok().filter(|new| new.is_file() && now.size == 0) else {
                        continue;
                    };
                    // Git can also have written that after the last sign of the attempt.
                    let finished_at = finished_at.filter(|_| new.len() == 0);
                    was_by(
                        now.dates[1],
                        finished_at.unwrap_or(*alive_at).max(*alive_at),
                    )
                }
                _ if !was_there => continue,
                _ => {
                    was_by(self.directory_date(path), *alive_at) || new.is_err() && *has_removed_all
                }
            };
            if (is_from_git || known.contains(*path)) && !back.contains(*path) {
                lost.to_git.push(path.to_path_buf());
            } else {
                lost.to_human.insert(path.to_path_buf());
            }
        }
        lost
    }

    /// When something was last added to the directory of this file or removed from it. If that is
    /// gone as well, it is the one where it was.
    fn directory_date(&self, path: &Path) -> Date {
        let directories = path.ancestors().skip(1);
        let mut found = directories.filter_map(|it| self.checkout.join(it).symlink_metadata().ok());
        let found = found.find(Metadata::is_dir);
        found.map_or((i64::MAX, 0), |it| (it.ctime(), it.ctime_nsec()))
    }

    /// Whether the checkout has the whole file that Git has written there.
    fn is_complete(&self, path: &Path) -> bool {
        let written = self.directory.join(WRITTEN).join(path);
        let [found, expected] = [self.checkout.join(path), written].map(|it| it.symlink_metadata());
        let has_same_length =
            matches!((found, expected), (Ok(found), Ok(expected)) if found.len() == expected.len());
        has_same_length && self.is_as_written(path)
    }

    /// Do not touch these files.
    pub fn leave_alone(&mut self, paths: &HashSet<PathBuf>) {
        self.places.retain(|place| !paths.contains(place.path));
    }

    pub fn checkout(&self) -> &'a Path {
        self.checkout
    }

    pub fn paths(&self) -> Vec<PathBuf> {
        let paths = self.places.iter().map(|place| place.path.to_path_buf());
        paths.collect()
    }

    /// The paths at which the checkout still has what Git has written for the new commit, as
    /// they are in [`WRITTEN`]. What the human has changed in the meantime is not among them.
    pub(super) fn as_written(&self) -> Vec<PathBuf> {
        let paths = self.places.iter().map(|place| place.path);
        let paths = paths.filter(|path| self.is_complete(path));
        paths.map(PathBuf::from).collect()
    }

    /// Put back what was there, once. A file only changes if it is what Git has written: what
    /// the human has changed in the meantime stays.
    ///
    /// `write` has Git write these files of the old commit to an empty directory, and says
    /// whether it could. `note` hears of each file right before it is there again: if this is
    /// interrupted, the human can have deleted it since.
    pub fn put_back(
        &self,
        write: impl Fn(&[&Path], &Path) -> bool,
        note: impl Fn(&Path),
    ) -> PutBack {
        let mut result = PutBack::default();
        self.remove_new_files(&mut result);
        let lost = self.lost_files(&mut result);
        if lost.is_empty() {
            return result;
        }
        // The disk may be full. Nothing is compared with these files from here on.
        let _ = fs::remove_dir_all(self.directory.join(WRITTEN));

        let paths: Vec<&Path> = lost.iter().map(|lost| lost.path).collect();
        let directory = self.directory.join("old");
        let write = |paths: &[&Path]| {
            let _ = fs::remove_dir_all(&directory);
            fs::create_dir(&directory).is_ok() && write(paths, &directory)
        };
        let has_all = write(&paths);
        for lost in &lost {
            // One that fails is not to keep back the others.
            let outcome = if has_all || write(&[lost.path]) {
                note(lost.path);
                self.put_back_file(lost, &directory.join(lost.path))
            } else {
                Err(io::ErrorKind::Other.into())
            };
            result.note(lost.path, outcome);
        }
        result
    }

    /// A new directory can be where a file was, so these have to go before anything comes back.
    fn remove_new_files(&self, result: &mut PutBack) {
        for place in &self.places {
            let file = self.checkout.join(place.path);
            let is_new = place.is_added || !matches!(place.before, Found::File(_));
            if is_new && self.is_as_written(place.path) {
                result.note(place.path, fs::remove_file(file));
            } else if place.before == Found::Nothing
                && is_directory(&self.directory.join(WRITTEN).join(place.path))
                && fs::remove_dir(file).is_ok()
            {
                // Git has made it for a submodule.
                result.has_changed = true;
            }
        }
        // From the inside to the outside. One stays if the human has put something into it.
        for directory in self.new_directories.iter().rev() {
            result.has_changed |= fs::remove_dir(self.checkout.join(directory)).is_ok();
        }
        // An empty one that was where a file belongs, or that of a submodule.
        for place in &self.places {
            if place.before == Found::Directory
                && find(self.checkout, place.path) == Some(Found::Nothing)
            {
                let made = fs::create_dir_all(self.checkout.join(place.path));
                result.note(place.path, made);
            }
        }
    }

    /// The files that have to come back. Those that have no place any more are noted as left.
    fn lost_files(&self, result: &mut PutBack) -> Vec<Missing<'a>> {
        let mut lost = Vec::new();
        // What is at the path of an added file belongs to an old one, if anything does: on some
        // disks `a` and `A` are the same file.
        for place in self.places.iter().filter(|place| !place.is_added) {
            let Found::File(before) = place.before else {
                continue;
            };
            let path = place.path;
            let instead = match find(self.checkout, path) {
                Some(Found::Nothing) => None,
                // The human has put something into it, or a file where a directory was.
                Some(Found::Directory) if fs::remove_dir(self.checkout.join(path)).is_ok() => None,
                Some(Found::Directory) | None => {
                    result.note(path, Err(io::ErrorKind::AlreadyExists.into()));
                    continue;
                }
                Some(Found::File(now)) if self.is_new(path, before, now) => Some(now),
                Some(Found::File(_)) => continue,
            };
            lost.push(Missing { path, instead });
        }
        lost
    }

    fn put_back_file(&self, lost: &Missing<'_>, old: &Path) -> io::Result<()> {
        let file = self.checkout.join(lost.path);
        let Some(instead) = lost.instead else {
            fs::create_dir_all(file.parent().unwrap_or(self.checkout))?;
            return match link_or_copy(old, &file) {
                // The human has just made a new one.
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
                outcome => outcome,
            };
        };
        if find(self.checkout, lost.path) != Some(Found::File(instead)) {
            // They have just changed it.
            return Ok(());
        }
        // This way it is never missing. It does not work from one disk to another.
        fs::rename(old, &file).or_else(|_| {
            fs::remove_file(&file)?;
            link_or_copy(old, &file)
        })
    }

    /// Whether Git has written the file that is there `now`.
    ///
    /// The old one can be the beginning of the new one, so what is in it does not always tell.
    /// Neither does the identity: a disk soon uses the number of a file again, and the dates
    /// of two files are the same if they are made within a few milliseconds.
    fn is_new(&self, path: &Path, before: Identity, now: Identity) -> bool {
        let written = self.directory.join(WRITTEN).join(path);
        let is_complete = || {
            written
                .symlink_metadata()
                .is_ok_and(|it| it.size() == now.size)
        };
        self.is_as_written(path) && (now != before || is_complete())
    }

    /// Whether this is a file with what Git has written there. If the disk is full, that is
    /// only the beginning of it.
    fn is_as_written(&self, path: &Path) -> bool {
        let written = self.directory.join(WRITTEN).join(path);
        matches!(find(self.checkout, path), Some(Found::File(_)))
            && is_beginning(&self.checkout.join(path), &written).unwrap_or(false)
    }
}

/// Whether what has this `date` on the disk certainly happened by that `moment`.
///
/// HFS+ only keeps whole seconds and FAT every other one, so it can have been up to two seconds
/// later than the date says. And exFAT has none for the outermost directory, which is then 0.
fn was_by(date: Date, moment: Date) -> bool {
    const ROUNDED: i64 = 2;
    let (mut seconds, nanoseconds) = date;
    if nanoseconds == 0 {
        seconds = seconds.saturating_add(ROUNDED);
    }
    date.0 > 0 && (seconds, nanoseconds) <= moment
}

/// What is at `path`. `None` if a directory on the way there is none.
fn find(checkout: &Path, path: &Path) -> Option<Found> {
    match taken_place(checkout, path) {
        None => Some(Found::Nothing),
        Some(place) if place != path => None,
        Some(_) => Some(match checkout.join(path).symlink_metadata() {
            Ok(found) if found.is_dir() => Found::Directory,
            Ok(found) => Found::File(Identity::of(&found)),
            Err(_) => Found::Nothing,
        }),
    }
}

/// Where something is that stands in the way of `path`, or belongs to a file that goes away:
/// at `path` itself, or at a directory on the way there that is none.
pub(super) fn taken_place<'a>(checkout: &Path, path: &'a Path) -> Option<&'a Path> {
    let on_the_way: Vec<&Path> = path.ancestors().collect();
    // From the outside to the inside. The last ancestor of a relative path is empty.
    for place in on_the_way.into_iter().rev().skip(1) {
        let found = checkout.join(place).symlink_metadata().ok()?;
        if place == path || !found.is_dir() {
            return Some(place);
        }
    }
    None
}

/// Whether it is one itself, and not just a link to one.
fn is_directory(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|found| found.is_dir())
}

/// Give a file or a symbolic link a second name, or make a copy where that is not possible, such
/// as on another disk. It fails if there is something at `to`.
fn link_or_copy(from: &Path, to: &Path) -> io::Result<()> {
    match fs::hard_link(from, to) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => copy(from, to),
        outcome => outcome,
    }
}

fn copy(from: &Path, to: &Path) -> io::Result<()> {
    let found = from.symlink_metadata()?;
    if found.is_symlink() {
        return symlink(fs::read_link(from)?, to);
    }
    let mut copy = File::create_new(to)?;
    let copied = io::copy(&mut File::open(from)?, &mut copy)
        .and_then(|_| copy.set_permissions(found.permissions()));
    copied.inspect_err(|_| {
        let _ = fs::remove_file(to);
    })
}

/// Whether both are files of the same kind, and `whole` begins with what is in `part`.
fn is_beginning(part: &Path, whole: &Path) -> io::Result<bool> {
    let (found, expected) = (part.symlink_metadata()?, whole.symlink_metadata()?);
    if found.file_type() != expected.file_type() {
        return Ok(false);
    }
    if found.is_symlink() {
        return Ok(fs::read_link(part)? == fs::read_link(whole)?);
    }
    // Some disks do not know this, and say the same about every file.
    let is_executable = |it: &Metadata| it.mode() & 0o111 != 0;
    let has_other_mode =
        found.dev() == expected.dev() && is_executable(&found) != is_executable(&expected);
    if !found.is_file() || has_other_mode || found.len() > expected.len() {
        return Ok(false);
    }
    let (mut part, mut whole) = (File::open(part)?, File::open(whole)?);
    let (mut some, mut same) = ([0; 16 * 1024], [0; 16 * 1024]);
    loop {
        let length = part.read(&mut some)?;
        if length == 0 {
            return Ok(true);
        }
        match whole.read_exact(&mut same[..length]) {
            Ok(()) if some[..length] == same[..length] => {}
            Err(error) if error.kind() != io::ErrorKind::UnexpectedEof => return Err(error),
            // The human is writing to it now.
            _ => return Ok(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::cell::RefCell;
    use std::os::unix::fs::PermissionsExt;

    use tempfile::TempDir;

    use crate::service::bundle::tests::everything_in;

    /// A checkout, and what Git writes there of the old and the new commit.
    struct Trial {
        dir: TempDir,
        checkout: PathBuf,
        /// Whether another process puts it back, which knows only what was kept in a file.
        is_later: bool,
    }

    impl Trial {
        /// Each file has its own name as its content, with `old` or `new` before it.
        fn new(old: &[&str], new: &[&str]) -> Self {
            let dir = tempfile::tempdir().expect("tempdir");
            let checkout = dir.path().join("checkout");
            fs::create_dir(&checkout).expect("mkdir");
            for file in old {
                write(&checkout.join(file), &format!("old {file}"));
            }
            let trial = Self {
                dir,
                checkout,
                is_later: false,
            };
            fs::create_dir(trial.temporary().join(WRITTEN)).expect("mkdir");
            for file in new {
                trial.will_write(file);
            }
            trial
        }

        fn temporary(&self) -> &Path {
            self.dir.path()
        }

        fn will_write(&self, file: &str) {
            let place = self.temporary().join(WRITTEN).join(file);
            write(&place, &format!("new {file}"));
        }

        /// What is there after `git` has been at it and all is put back, and how that went.
        fn put_back(&self, changed: &[&str], added: &[&str], git: impl FnOnce(&Path)) -> PutBack {
            self.put_back_with(changed, added, git, |_| true)
        }

        /// The same if Git can write only some of the old files again.
        fn put_back_with(
            &self,
            changed: &[&str],
            added: &[&str],
            git: impl FnOnce(&Path),
            can_write: impl Fn(&Path) -> bool,
        ) -> PutBack {
            let [changed, added] =
                [changed, added].map(|it| it.iter().map(PathBuf::from).collect::<Vec<_>>());
            let paths = (&changed[..], &added[..]);
            let files = OldFiles::look(&self.checkout, paths, self.temporary());
            git(&self.checkout);
            let entries = files.entries();
            let seen = Seen::from_entries(entries.iter().map(Vec::as_slice)).expect("entries");
            let files = if self.is_later {
                OldFiles::seen(&self.checkout, &seen, self.temporary())
            } else {
                files
            };
            let write_old = |paths: &[&Path], to: &Path| {
                assert!(!self.temporary().join(WRITTEN).exists(), "takes up room");
                paths.iter().all(|path| {
                    write(&to.join(path), &format!("old {}", path.display()));
                    can_write(path)
                })
            };
            files.put_back(write_old, |_| ())
        }
    }

    fn write(file: &Path, content: &str) {
        fs::create_dir_all(file.parent().expect("a directory")).expect("mkdir");
        fs::write(file, content).expect("write");
    }

    /// As Git does it: the old file goes first.
    fn replace(file: &Path, content: &str) {
        fs::remove_file(file).expect("remove");
        write(file, content);
    }

    fn read(file: &Path) -> String {
        fs::read_to_string(file).expect("read")
    }

    const NOTHING: [PathBuf; 0] = [];

    #[test]
    fn everything_is_as_it_was_wherever_git_stopped() {
        let old = ["a", "b", "goes", "deep/down/goes", "stays"];
        for (stopped_after, is_later) in (0..=6).flat_map(|it| [(it, false), (it, true)]) {
            let mut trial = Trial::new(&old, &["a", "b", "new/one", "new/two"]);
            trial.is_later = is_later;
            write(&trial.checkout.join("notes"), "mine");
            fs::create_dir(trial.checkout.join("empty")).expect("mkdir");
            let before = everything_in(&trial.checkout);

            let changed = ["a", "b", "deep/down/goes", "goes"];
            let result = trial.put_back(&changed, &["new/one", "new/two"], |checkout| {
                let steps: [&dyn Fn(); 6] = [
                    &|| fs::remove_file(checkout.join("goes")).expect("remove"),
                    &|| fs::remove_dir_all(checkout.join("deep")).expect("remove"),
                    &|| replace(&checkout.join("a"), "new a"),
                    // The disk is full.
                    &|| replace(&checkout.join("b"), "ne"),
                    &|| write(&checkout.join("new/one"), "new new/one"),
                    &|| write(&checkout.join("new/two"), ""),
                ];
                steps.iter().take(stopped_after).for_each(|step| step());
            });

            assert!(everything_in(&trial.checkout) == before, "{stopped_after}");
            assert_eq!(result.left, NOTHING);
            assert_eq!(result.has_changed, stopped_after > 0);
        }
    }

    #[test]
    fn what_the_human_has_changed_meanwhile_stays() {
        for is_later in [false, true] {
            let mut trial = Trial::new(&["a", "b", "goes"], &["a", "b", "new/one", "new/two"]);
            trial.is_later = is_later;
            let changed = ["a", "b", "goes"];

            let result = trial.put_back(&changed, &["new/one", "new/two"], |checkout| {
                // Instead of what Git has written, after it, and where Git has not been.
                replace(&checkout.join("a"), "mine");
                fs::write(checkout.join("b"), "old b, and mine").expect("write");
                replace(&checkout.join("goes"), "mine");
                write(&checkout.join("new/one"), "new new/one, and mine");
                write(&checkout.join("new/two"), "new new/two");
                write(&checkout.join("new/three"), "mine");
            });

            assert!(result.has_changed);
            assert_eq!(result.left, NOTHING);
            let content = |file: &str| read(&trial.checkout.join(file));
            assert_eq!(content("a"), "mine");
            assert_eq!(content("b"), "old b, and mine");
            assert_eq!(content("goes"), "mine");
            assert_eq!(content("new/one"), "new new/one, and mine");
            assert_eq!(content("new/three"), "mine");
            assert!(!trial.checkout.join("new/two").exists());
        }
    }

    /// Nobody knows any more whether it is the old one, but it has the old content in any case.
    #[test]
    fn a_file_that_only_gets_longer_is_the_old_one_also_later() {
        for has_begun in [false, true] {
            let mut trial = Trial::new(&["a"], &[]);
            trial.is_later = true;
            let longer = "old a, and more";
            write(&trial.temporary().join(WRITTEN).join("a"), longer);

            let result = trial.put_back(&["a"], &[], |checkout| {
                if has_begun {
                    replace(&checkout.join("a"), "old a, an");
                }
            });

            assert_eq!(result.left, NOTHING);
            assert_eq!(read(&trial.checkout.join("a")), "old a");
        }
    }

    /// What is gone or empty is only from Git if it was so while the attempt was alive, or if Git
    /// had certainly got that far.
    #[test]
    fn a_file_that_the_human_has_removed_is_told_from_one_that_git_has() {
        let old = ["deep/a", "b", "grows", "goes", "other/goes"];
        let new = ["deep/a", "b", "grows", "added"];
        let changed = ["b", "deep/a", "goes", "grows", "other/goes"].map(PathBuf::from);
        let added = ["added"].map(PathBuf::from);
        // What Git did before the last sign of life, what happened after it, and what is then
        // from Git and from the human.
        type Case<'a> = (
            &'a [&'a str],
            &'a [&'a str],
            bool,
            &'a [&'a str],
            &'a [&'a str],
        );
        let cases: [Case<'_>; 8] = [
            (&[], &[], false, &[], &[]),
            (&["rm b"], &[], false, &["b"], &[]),
            (&["empty b"], &["rm deep/a"], false, &["b"], &["deep/a"]),
            (&[], &["rm b", "empty deep/a"], false, &[], &["b", "deep/a"]),
            // Something else has changed in the same directory.
            (&["rm b"], &["write notes"], false, &[], &["b"]),
            // Git removes what is gone in the new commit before it writes the first file.
            (
                &[],
                &["rm goes", "rm other"],
                false,
                &[],
                &["goes", "other/goes"],
            ),
            (
                &[],
                &["rm goes", "rm other", "new added", "empty b"],
                false,
                &["goes", "other/goes"],
                &["b"],
            ),
            (&[], &["rm goes", "rm b"], true, &["goes"], &["b"]),
        ];
        for (before, after, has_finished, to_git, to_human) in cases {
            let trial = Trial::new(&old, &new);
            let root = &trial.checkout;
            // The old one is the beginning of the new one, which says nothing.
            write(
                &trial.temporary().join(WRITTEN).join("grows"),
                "old grows, and more",
            );
            let files = OldFiles::look(root, (&changed, &added), trial.temporary());
            let act = |actions: &[&str]| {
                for action in actions {
                    let (what, name) = action.split_once(' ').expect("an action");
                    let file = root.join(name);
                    match what {
                        "rm" if file.is_dir() => fs::remove_dir_all(file).expect("remove"),
                        "rm" => fs::remove_file(file).expect("remove"),
                        "empty" => fs::write(file, "").expect("write"),
                        "new" => write(&file, &format!("new {name}")),
                        _ => write(&file, "mine"),
                    }
                }
            };
            act(before);
            let sign = trial.temporary().join("sign of life");
            fs::write(&sign, "").expect("write");
            let sign = sign.metadata().expect("metadata");
            // The next date of the disk.
            std::thread::sleep(std::time::Duration::from_millis(20));
            act(after);

            let [known, back] = [HashSet::new(), HashSet::new()];
            let mut interruption = Interruption {
                alive_at: (sign.mtime(), sign.mtime_nsec()),
                has_finished,
                finished_at: None,
                lost: &known,
                back: &back,
            };
            let lost = files.lost(&interruption);

            let paths = |names: &[&str]| names.iter().map(PathBuf::from).collect::<HashSet<_>>();
            let name = format!("{before:?}, {after:?}");
            assert_eq!(
                lost.to_git.iter().cloned().collect::<HashSet<_>>(),
                paths(to_git),
                "{name}"
            );
            assert_eq!(lost.to_human, paths(to_human), "{name}");

            // Somebody has found it out before, and was interrupted as well.
            let known = paths(to_human);
            interruption.lost = &known;
            assert_eq!(files.lost(&interruption).to_human, HashSet::new(), "{name}");

            // They had put it back, and it is gone or empty all the same.
            let back = paths(to_git);
            interruption.back = &back;
            assert_eq!(files.lost(&interruption).to_human, back, "{name}");
        }
    }

    /// Git writes an empty file there as well, so only the date tells.
    #[test]
    fn a_file_that_the_human_has_emptied_is_told_from_one_that_is_to_be_empty() {
        let trial = Trial::new(&["before", "after", "goes"], &[]);
        let names = ["before", "after", "goes", "added"].map(PathBuf::from);
        for empty in ["before", "after", "added"] {
            write(&trial.temporary().join(WRITTEN).join(empty), "");
        }
        let paths = (&names[..3], &names[3..]);
        let files = OldFiles::look(&trial.checkout, paths, trial.temporary());
        let [before, after, goes, added] = names.each_ref().map(|it| trial.checkout.join(it));
        let date = |file: &Path| Identity::of(&file.symlink_metadata().expect("metadata")).dates[1];
        let pause = || std::thread::sleep(std::time::Duration::from_millis(20));

        replace(&before, "");
        pause();
        for file in [&after, &goes, &added] {
            write(file, "");
        }

        let nothing = HashSet::new();
        let (git, human) = (&names[..1], &names[1..2]);
        for (finished_at, to_git, to_human) in [
            (None, git.to_vec(), [human, &names[3..]].concat()),
            // Only the attempt was killed, and Git went on.
            (
                Some(date(&added)),
                names[..2].iter().chain(&names[3..]).cloned().collect(),
                vec![],
            ),
        ] {
            let lost = files.lost(&Interruption {
                alive_at: date(&before),
                has_finished: finished_at.is_some(),
                finished_at,
                lost: &nothing,
                back: &nothing,
            });
            assert_eq!(lost.to_git, to_git);
            assert_eq!(lost.to_human, HashSet::from_iter(to_human));
        }
    }

    #[test]
    fn a_date_that_a_disk_has_rounded_says_less() {
        let moment = (100, 500);
        for (date, expected) in [
            ((100, 499), true),
            ((100, 500), true),
            ((100, 501), false),
            ((98, 0), true),
            // It may have been at 100.9.
            ((99, 0), false),
            ((100, 0), false),
            // There is none.
            ((0, 0), false),
            ((i64::MAX, 0), false),
        ] {
            assert_eq!(was_by(date, moment), expected, "{date:?}");
        }
    }

    /// Whoever is killed in between does not know whether it is there, and that says so.
    #[test]
    fn a_file_is_noted_before_it_is_back() {
        let trial = Trial::new(&["a", "goes"], &["a"]);
        let changed = ["a", "goes"].map(PathBuf::from);
        let files = OldFiles::look(&trial.checkout, (&changed, &[]), trial.temporary());
        replace(&trial.checkout.join("a"), "new a");
        fs::remove_file(trial.checkout.join("goes")).expect("remove");
        let noted = RefCell::new(Vec::new());

        let result = files.put_back(
            |paths, to| {
                assert!(noted.borrow().is_empty(), "this takes a while");
                paths.iter().for_each(|it| write(&to.join(it), "old"));
                true
            },
            |path| {
                let there = fs::read_to_string(trial.checkout.join(path)).ok();
                assert_ne!(there.as_deref(), Some("old"));
                noted.borrow_mut().push(path.to_path_buf());
            },
        );

        assert_eq!(result.left, NOTHING);
        assert_eq!(noted.into_inner(), changed);
    }

    #[test]
    fn an_entry_that_nobody_has_written_is_refused() {
        for entry in ["", "changed, was ", "added, was a file", "first"] {
            assert_eq!(Seen::from_entries([entry.as_bytes()].into_iter()), None);
        }
    }

    /// Such as a changelog.
    #[test]
    fn a_file_that_only_gets_longer_is_not_taken_for_a_new_one() {
        let trial = Trial::new(&["a"], &["b"]);
        write(
            &trial.temporary().join(WRITTEN).join("a"),
            "old a, and more",
        );

        let result = trial.put_back(&["a"], &["b"], |_| ());

        assert!(!result.has_changed);
        assert_eq!(read(&trial.checkout.join("a")), "old a");
    }

    /// While Git writes the old files once more.
    #[test]
    fn what_the_human_changes_at_the_last_moment_stays() {
        let trial = Trial::new(&["a", "goes"], &["a"]);
        let git = |checkout: &Path| {
            replace(&checkout.join("a"), "new a");
            fs::remove_file(checkout.join("goes")).expect("remove");
        };

        let result = trial.put_back_with(&["a", "goes"], &[], git, |path| {
            write(&trial.checkout.join(path), "mine");
            true
        });

        assert_eq!(result.left, NOTHING);
        assert_eq!(read(&trial.checkout.join("a")), "mine");
        assert_eq!(read(&trial.checkout.join("goes")), "mine");
    }

    #[test]
    fn a_directory_and_a_file_change_places() {
        for is_later in [false, true] {
            let mut trial = Trial::new(&["one", "two/file"], &["one/file", "two", "three"]);
            trial.is_later = is_later;
            fs::create_dir(trial.checkout.join("three")).expect("mkdir");
            let before = everything_in(&trial.checkout);

            let added = ["one/file", "three", "two"];
            let result = trial.put_back(&["one", "two/file"], &added, |checkout| {
                fs::remove_file(checkout.join("one")).expect("remove");
                write(&checkout.join("one/file"), "new one/file");
                fs::remove_dir_all(checkout.join("two")).expect("remove");
                write(&checkout.join("two"), "new two");
                fs::remove_dir(checkout.join("three")).expect("remove");
                write(&checkout.join("three"), "new three");
            });

            assert!(everything_in(&trial.checkout) == before);
            assert_eq!(result.left, NOTHING);
        }
    }

    #[test]
    fn what_has_no_place_any_more_is_named() {
        let trial = Trial::new(&["one", "two/file"], &["one/file", "two"]);

        let changed = ["one", "two/file"];
        let result = trial.put_back(&changed, &["one/file", "two"], |checkout| {
            fs::remove_file(checkout.join("one")).expect("remove");
            write(&checkout.join("one/file"), "new one/file");
            write(&checkout.join("one/notes"), "mine");
            fs::remove_dir_all(checkout.join("two")).expect("remove");
            write(&checkout.join("two"), "mine");
        });

        assert_eq!(result.left, changed.map(PathBuf::from));
        assert!(!trial.checkout.join("one/file").exists());
        assert_eq!(read(&trial.checkout.join("one/notes")), "mine");
        assert_eq!(read(&trial.checkout.join("two")), "mine");
    }

    #[test]
    fn a_file_that_git_cannot_write_again_does_not_keep_back_the_others() {
        let trial = Trial::new(&["a", "b", "c"], &["a", "b", "c"]);
        let tried = RefCell::new(Vec::new());
        let git = |checkout: &Path| {
            for file in ["a", "b", "c"] {
                replace(&checkout.join(file), &format!("new {file}"));
            }
        };

        let result = trial.put_back_with(&["a", "b", "c"], &[], git, |path| {
            tried.borrow_mut().push(path.to_path_buf());
            path != Path::new("b")
        });

        assert_eq!(result.left, [PathBuf::from("b")]);
        assert!(result.has_changed);
        let content = ["a", "b", "c"].map(|file| read(&trial.checkout.join(file)));
        assert_eq!(content, ["old a", "new b", "old c"]);
        // All at once first.
        let tried = tried.into_inner();
        assert_eq!(tried, ["a", "b", "a", "b", "c"].map(PathBuf::from));
    }

    #[test]
    fn a_name_that_changed_only_its_case_comes_back() {
        for is_later in [false, true] {
            let mut trial = Trial::new(&["first"], &["First"]);
            trial.is_later = is_later;

            let result = trial.put_back(&["first"], &["First"], |checkout| {
                fs::remove_file(checkout.join("first")).expect("remove");
                write(&checkout.join("First"), "new First");
            });

            assert_eq!(result.left, NOTHING);
            let names = fs::read_dir(&trial.checkout).expect("directory");
            let names: Vec<_> = names
                .map(|entry| entry.expect("entry").file_name())
                .collect();
            assert_eq!(names, ["first"]);
            assert_eq!(read(&trial.checkout.join("first")), "old first");
        }
    }

    /// Where a file cannot have a second name.
    #[test]
    fn a_copy_is_like_the_file_and_overwrites_nothing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let [file, link, to] = ["file", "link", "to"].map(|name| dir.path().join(name));
        fs::write(&file, "content").expect("write");
        fs::set_permissions(&file, fs::Permissions::from_mode(0o750)).expect("chmod");
        symlink("nowhere", &link).expect("link");
        for from in [&file, &link] {
            copy(from, &to).expect("copy");
            assert!(is_beginning(from, &to).expect("compare"));
            assert!(is_beginning(&to, from).expect("compare"));
            let [one, other] = [from, &to].map(|it| it.symlink_metadata().expect("metadata"));
            assert_eq!(one.mode(), other.mode());
            copy(from, &to).expect_err("there is something");
            fs::remove_file(&to).expect("remove");
        }
        assert!(!is_beginning(&file, &link).expect("compare"));
    }
}
