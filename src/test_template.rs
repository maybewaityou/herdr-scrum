//! Repositories that many unit tests begin with. Git makes them once.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

/// The files of a directory, as the processes that made them have left them. Another test gets
/// the same ones without these processes, which would take far longer than writing the files.
#[derive(PartialEq)]
pub struct Template {
    /// Where the files were. Some of them name this place, such as the settings of a clone.
    root: Vec<u8>,
    /// Each directory comes before what is in it.
    entries: Vec<(PathBuf, Entry)>,
}

#[derive(PartialEq)]
enum Entry {
    Directory,
    File {
        content: Vec<u8>,
        mode: u32,
        names_root: bool,
    },
    Link(PathBuf),
}

impl Template {
    /// The files that are in `root` now. The examples of hooks are left out, which Git puts into
    /// every repository and never runs.
    pub fn of(root: &Path) -> Self {
        let mut template = Self {
            root: root.as_os_str().as_encoded_bytes().to_vec(),
            entries: Vec::new(),
        };
        template.add(root, Path::new(""));
        template
    }

    fn add(&mut self, root: &Path, directory: &Path) {
        let found = fs::read_dir(root.join(directory)).expect("a directory");
        let names = found.map(|entry| entry.expect("an entry").file_name());
        let mut names: Vec<_> = names.collect();
        names.sort();
        for name in names {
            let path = directory.join(name);
            if path.extension() == Some(OsStr::new("sample")) {
                continue;
            }
            let place = root.join(&path);
            let kind = place.symlink_metadata().expect("an entry");
            if kind.is_dir() {
                self.entries.push((path.clone(), Entry::Directory));
                self.add(root, &path);
                continue;
            }
            let entry = if kind.is_symlink() {
                Entry::Link(fs::read_link(&place).expect("a link"))
            } else {
                let content = fs::read(&place).expect("a file");
                Entry::File {
                    names_root: content.windows(self.root.len()).any(|it| it == self.root),
                    mode: kind.permissions().mode(),
                    content,
                }
            };
            self.entries.push((path, entry));
        }
    }

    /// Write the files to `root`, where there are none of them yet. They are as new as if they
    /// had been edited: `git update-index --refresh` has Git see that nothing has changed.
    pub fn write_to(&self, root: &Path) {
        fs::create_dir_all(root).expect("a directory");
        for (path, entry) in &self.entries {
            let place = root.join(path);
            match entry {
                Entry::Directory => fs::create_dir(&place).expect("a directory"),
                Entry::Link(to) => symlink(to, &place).expect("a link"),
                Entry::File {
                    content,
                    mode,
                    names_root,
                } => {
                    if *names_root {
                        let moved = self.moved(content, root.as_os_str().as_encoded_bytes());
                        fs::write(&place, moved).expect("write");
                    } else {
                        fs::write(&place, content).expect("write");
                    }
                    let mode = fs::Permissions::from_mode(*mode);
                    fs::set_permissions(&place, mode).expect("chmod");
                }
            }
        }
    }

    /// `content` with `root` wherever it names the place that the files were in.
    fn moved(&self, content: &[u8], root: &[u8]) -> Vec<u8> {
        let mut moved = Vec::new();
        let mut rest = content;
        while let Some((first, others)) = rest.split_first() {
            if let Some(after) = rest.strip_prefix(&*self.root) {
                moved.extend_from_slice(root);
                rest = after;
            } else {
                moved.push(*first);
                rest = others;
            }
        }
        moved
    }

    /// Whether `root` has exactly these files. What names their place may differ.
    pub fn is_in(&self, root: &Path) -> bool {
        Self::of(root).entries == self.entries
    }
}
