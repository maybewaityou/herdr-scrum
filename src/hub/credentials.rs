//! The file with the address of the Hub, and with the token and the key of this computer.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::code::HubUrl;
use super::secret::Secret;

/// What this computer needs to speak to its Hub. It is in a file of its own that only the
/// user can read, and nowhere else: neither in the database nor in a backup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Credentials {
    pub url: HubUrl,
    pub token: Secret,
    pub key: Secret,
}

impl Credentials {
    /// Where they are for the database at `database`.
    pub fn path(database: &Path) -> PathBuf {
        database.with_file_name("hub.json")
    }

    /// `None` if this computer is not connected to a Hub.
    pub fn load(path: &Path) -> io::Result<Option<Self>> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let credentials = serde_json::from_str(&text);
        // What serde has to say may quote the file.
        let damaged = |_| io::Error::new(io::ErrorKind::InvalidData, "the file is damaged");
        credentials.map(Some).map_err(damaged)
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        // A reader never finds half a file, nor one that others may read.
        let new = path.with_extension("json.new");
        remove(&new)?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&new)?;
        let written = file
            .write_all(serde_json::to_string_pretty(self)?.as_bytes())
            .and_then(|()| file.sync_all())
            .and_then(|()| fs::rename(&new, path));
        if written.is_err() {
            let _ = remove(&new);
        }
        written
    }

    /// `false` if there were none.
    pub fn remove(path: &Path) -> io::Result<bool> {
        remove(path)
    }
}

fn remove(path: &Path) -> io::Result<bool> {
    match fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn credentials(token: &str) -> Credentials {
        Credentials {
            url: HubUrl::parse("https://hub.example.com").expect("url"),
            token: Secret::new(token),
            key: Secret::new("ab".repeat(32)),
        }
    }

    #[test]
    fn only_the_user_can_read_the_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = Credentials::path(&dir.path().join("scrum.db"));
        assert_eq!(path, dir.path().join("hub.json"));
        assert_eq!(Credentials::load(&path).expect("load"), None);
        assert!(!Credentials::remove(&path).expect("remove"));

        // Also in place of one that others could read, and after an interrupted attempt.
        for left in [&path, &dir.path().join("hub.json.new")] {
            fs::write(left, "{}").expect("write");
            fs::set_permissions(left, fs::Permissions::from_mode(0o644)).expect("chmod");
        }
        for token in ["hub_a", "hub_b"] {
            let credentials = credentials(token);
            credentials.save(&path).expect("save");
            assert_eq!(Credentials::load(&path).expect("load"), Some(credentials));
            let mode = fs::metadata(&path).expect("metadata").permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let files = fs::read_dir(dir.path()).expect("files").count();
        assert_eq!(files, 1, "nothing else is left");
        assert!(Credentials::remove(&path).expect("remove"));
        assert_eq!(Credentials::load(&path).expect("load"), None);
    }

    #[test]
    fn a_damaged_file_is_not_quoted() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("hub.json");
        for text in [
            r#"{"url": "https://hub.example.com", "token": "hub_secret", "key": 7}"#,
            r#"{"url": "hub_secret", "token": "hub_secret", "key": "k"}"#,
            "hub_secret",
        ] {
            fs::write(&path, text).expect("write");
            let error = Credentials::load(&path).expect_err("damaged");
            assert_eq!(error.to_string(), "the file is damaged");
        }
    }

    #[test]
    fn what_is_secret_is_not_in_debug_output() {
        let shown = format!("{:?}", credentials("hub_secret"));
        assert!(shown.contains("https://hub.example.com"), "{shown}");
        assert!(!shown.contains("hub_secret") && !shown.contains("abab"));
    }
}
