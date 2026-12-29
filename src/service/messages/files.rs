//! The files that belong to messages, such as Bundles, in a directory next to the database.
//! Each is named by its SHA-256, as in the messages.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Context;

use crate::hub::{Hub, HubError, LARGEST_FILE, sha256};
use crate::store::Store;

/// A file that no message needs is removed after this time. Its message may be about to be
/// written.
const UNUSED_FOR: Duration = Duration::from_secs(24 * 60 * 60);

/// Ends the name of the directory with the chunks of a file that is not complete.
const CHUNKS: &str = ".chunks";

#[derive(Debug, Clone)]
pub struct Files {
    dir: PathBuf,
}

impl Files {
    pub fn of(store: &Store) -> anyhow::Result<Self> {
        let database = store.path().context("the connection belongs to a file")?;
        Ok(Self {
            dir: database.with_file_name("hub-files"),
        })
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    pub fn has(&self, name: &str) -> bool {
        self.path(name).is_file()
    }

    /// `None` if there is no such file.
    pub fn read(&self, name: &str) -> anyhow::Result<Option<Vec<u8>>> {
        let path = self.path(name);
        match fs::read(&path) {
            Ok(file) => Ok(Some(file)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error).with_context(|| format!("read {}", path.display())),
        }
    }

    /// Keep a file for a message that is written after this. `write` gets the path at which to
    /// write it, and returns its SHA-256, or `None` if there is nothing to send.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "S-113 is the first item that sends a file with a message"
        )
    )]
    pub fn keep<T>(
        &self,
        write: impl FnOnce(&Path) -> anyhow::Result<(T, Option<String>)>,
    ) -> anyhow::Result<(T, Option<String>)> {
        self.create()?;
        let new = tempfile::Builder::new()
            .prefix("new-")
            .tempdir_in(&self.dir)
            .with_context(|| format!("create a directory in {}", self.dir.display()))?;
        let path = new.path().join("file");
        let (written, name) = write(&path)?;
        if let Some(name) = &name {
            fs::rename(&path, self.path(name)).context("keep a file for a message")?;
        }
        Ok((written, name))
    }

    /// Get a file from the Hub, or what is still missing of it. Before each further chunk,
    /// `goes_on` can do something else, and end this early.
    pub fn get(
        &self,
        hub: &Hub,
        board_id: &str,
        name: &str,
        mut goes_on: impl FnMut() -> bool,
    ) -> anyhow::Result<()> {
        let context = || format!("write to {}", self.dir.display());
        let chunks = self.dir.join(format!("{name}{CHUNKS}"));
        self.create()?;
        fs::create_dir_all(&chunks).with_context(context)?;
        let chunk = |index: usize| chunks.join(index.to_string());
        // The last one that is there comes again, to know how many there have to be.
        let here = (0..).take_while(|index| chunk(*index).is_file()).count();
        for index in here.saturating_sub(1).. {
            let part = hub.chunk(board_id, name, index)?;
            write(&chunk(index), &part.data).with_context(context)?;
            if index + 1 >= part.chunks {
                break;
            }
            if !goes_on() {
                return Ok(());
            }
        }

        let mut file = Vec::new();
        for index in (0..).take_while(|index| chunk(*index).is_file()) {
            file.extend(fs::read(chunk(index)).with_context(context)?);
            if file.len() > LARGEST_FILE {
                break;
            }
        }
        let is_right = sha256(&file) == name;
        if is_right {
            write(&self.path(name), &file).with_context(context)?;
        }
        // If it is not the right one, the next attempt begins again.
        fs::remove_dir_all(&chunks).with_context(context)?;
        if !is_right {
            return Err(HubError::DamagedFile.into());
        }
        Ok(())
    }

    fn create(&self) -> anyhow::Result<()> {
        fs::create_dir_all(&self.dir).with_context(|| format!("create {}", self.dir.display()))
    }

    /// Remove what no message needs, by the names of those that one does.
    pub fn remove_unused(&self, used: &HashSet<String>) -> anyhow::Result<()> {
        let context = || format!("clean up {}", self.dir.display());
        let entries = match fs::read_dir(&self.dir) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            entries => entries.with_context(context)?,
        };
        for entry in entries {
            let entry = entry.with_context(context)?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let changed = entry.metadata().and_then(|it| it.modified());
            let is_old = changed.is_ok_and(|at| at.elapsed().is_ok_and(|age| age > UNUSED_FOR));
            if !is_old || used.contains(name.strip_suffix(CHUNKS).unwrap_or(&name)) {
                continue;
            }
            let path = entry.path();
            let removed = match path.is_dir() {
                true => fs::remove_dir_all(&path),
                false => fs::remove_file(&path),
            };
            removed.with_context(context)?;
        }
        Ok(())
    }
}

/// Write a file that is either there completely or not at all, also after a power failure: the
/// Hub does not have it any more then.
fn write(path: &Path, contents: &[u8]) -> io::Result<()> {
    let new = path.with_extension("new");
    let mut file = File::create(&new)?;
    file.write_all(contents)?;
    file.sync_all()?;
    fs::rename(&new, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::time::SystemTime;

    use super::super::super::hub::{connection, hub, tests::Computer};
    use super::super::super::shared_boards::tests::main_machine;
    use crate::test_hub::TestHub;

    const FILE: &[u8] = b"in five chunks";

    fn main(hub_: &TestHub) -> (Computer, Hub, String) {
        let (mut mac, _) = main_machine(hub_);
        let (credentials, _) = connection(&mut mac.store).expect("connected");
        let board = hub_.board("demo")[0].clone();
        (mac, hub(&credentials), board)
    }

    #[test]
    fn an_interrupted_download_goes_on_where_it_stopped() {
        let test_hub = TestHub::start();
        test_hub.set_chunk_size(3);
        let (mac, hub, board) = main(&test_hub);
        let files = Files::of(&mac.store).expect("a directory");
        let name = sha256(FILE);
        hub.upload(&board, &name, FILE, || true).expect("upload");
        let gets = || test_hub.times("blobs.get").len();

        let mut more = 2;
        let mut goes_on = || {
            more -= 1;
            more > 0
        };
        files
            .get(&hub, &board, &name, &mut goes_on)
            .expect("a part");
        assert_eq!((files.has(&name), gets()), (false, 2));
        files.get(&hub, &board, &name, || true).expect("the rest");
        assert_eq!(
            gets(),
            2 + 1 + 3,
            "the last one that was there, and the others"
        );
        assert_eq!(files.read(&name).expect("read").as_deref(), Some(FILE));

        // Whatever is left of an attempt that went wrong does not spoil the next one.
        let another = sha256(b"another");
        test_hub.set_file("demo", &another, Some(FILE));
        let error = files.get(&hub, &board, &another, || true);
        let error = error.expect_err("damaged");
        assert_eq!(error.downcast_ref(), Some(&HubError::DamagedFile));
        test_hub.set_file("demo", &another, Some(b"another"));
        files.get(&hub, &board, &another, || true).expect("right");
        let left = fs::read_dir(&files.dir).expect("list").count();
        assert_eq!(left, 2, "nothing but the two files");
    }

    #[test]
    fn a_file_that_no_message_needs_is_removed_after_a_day() {
        let test_hub = TestHub::start();
        let (mac, _, _) = main(&test_hub);
        let files = Files::of(&mac.store).expect("a directory");
        files
            .remove_unused(&HashSet::new())
            .expect("no directory yet");
        files.create().expect("create");
        for name in ["needed", "old", "new"] {
            fs::write(files.path(name), name).expect("write");
        }
        for name in ["needed.chunks", "old.chunks"] {
            fs::create_dir(files.path(name)).expect("create");
            fs::write(files.path(name).join("0"), "part").expect("write");
        }
        let earlier = SystemTime::now() - UNUSED_FOR - Duration::from_secs(1);
        for name in ["needed", "old", "needed.chunks", "old.chunks"] {
            let file = File::open(files.path(name)).expect("open");
            file.set_modified(earlier).expect("age");
        }
        let needed = HashSet::from(["needed".to_string()]);
        files.remove_unused(&needed).expect("clean up");
        let mut left: Vec<String> = (fs::read_dir(&files.dir).expect("list"))
            .map(|file| {
                file.expect("a file")
                    .file_name()
                    .into_string()
                    .expect("utf-8")
            })
            .collect();
        left.sort();
        assert_eq!(left, ["needed", "needed.chunks", "new"]);
    }
}
