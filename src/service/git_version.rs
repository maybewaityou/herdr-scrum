//! Which Git is here, and whether it is too old for the Base Branch of a board to follow.

use std::process::Command;
use std::time::Duration;

use crate::config::MIN_GIT_VERSION;
use crate::process;

/// More than enough for `git --version`, also on a busy computer.
const LIMIT: Duration = Duration::from_secs(10);

/// The version that `git --version` prints, such as `2.43.0`.
pub fn installed() -> Option<String> {
    let output = process::output_within(Command::new("git").arg("--version"), LIMIT).ok()??;
    if !output.status.success() {
        return None;
    }
    let said = String::from_utf8_lossy(&output.stdout);
    let said = said.trim();
    Some(
        said.strip_prefix("git version ")
            .unwrap_or(said)
            .to_string(),
    )
}

/// Git is older than [`MIN_GIT_VERSION`], so the Base Branch of another Machine cannot follow.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("git version {found} is too old; Git {minimum} or newer is needed", minimum = MIN_GIT_VERSION)]
pub struct GitTooOld {
    pub found: String,
}

/// `Some` if the Git here is too old for the Base Branch to follow. Nothing if nobody can tell.
pub fn too_old() -> Option<GitTooOld> {
    let found = installed()?;
    is_older(&found, MIN_GIT_VERSION).then_some(GitTooOld { found })
}

/// Whether `version` is older than `minimum`. It is not if nobody can tell.
pub fn is_older(version: &str, minimum: &str) -> bool {
    let versions = version_tuple(version).zip(version_tuple(minimum));
    versions.is_some_and(|(version, minimum)| version < minimum)
}

/// Extract the first `major.minor.patch` run of digits from a version string.
/// Handles `herdr 0.9.5`, `v0.10.0`, and `0.9.5-beta`.
pub fn version_tuple(text: &str) -> Option<(u64, u64, u64)> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let core: String = text[start..]
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let mut parts = core.split('.');
    Some((
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ))
}

#[cfg(test)]
mod tests {
    use super::{MIN_GIT_VERSION, is_older, version_tuple};

    #[test]
    fn parses_version_strings() {
        assert_eq!(version_tuple("herdr 0.9.5"), Some((0, 9, 5)));
        assert_eq!(version_tuple("v0.10.0"), Some((0, 10, 0)));
        assert_eq!(version_tuple("0.9.5-beta.1"), Some((0, 9, 5)));
        assert_eq!(version_tuple("no version here"), None);
        let git = |version: &str| version_tuple(&format!("git version {version}"));
        assert_eq!(git("2.30.2"), Some((2, 30, 2)));
        assert_eq!(git("2.54.0 (Apple Git-157)"), Some((2, 54, 0)));
        assert_eq!(git("2.45.1.windows.1"), Some((2, 45, 1)));
    }

    #[test]
    fn compares_versions_numerically() {
        assert!(version_tuple("0.9.4") < version_tuple("0.9.5"));
        assert!(version_tuple("0.10.0") > version_tuple("0.9.9"));
        assert!(is_older("2.29.9", MIN_GIT_VERSION));
        assert!(!is_older("2.30.0", MIN_GIT_VERSION));
    }
}
