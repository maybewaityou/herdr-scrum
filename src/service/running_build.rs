//! Whether this process still runs the version that Herdr starts.
//!
//! An update of the plugin does not end what is running. A board that is open
//! goes on with the old version until the user quits it.

use std::path::{Path, PathBuf};

use super::dod;
use crate::herdr::{Herdr, HerdrError, Plugin};

/// The build that `herdr-plugin.toml` has Herdr run, in the checkout of the plugin.
const BUILD: &str = "target/release/herdr-scrum";

/// The checkout with the build that this process was started from.
#[derive(Debug, Clone)]
pub struct RunningBuild {
    checkout: PathBuf,
    /// `None` if Git could not tell.
    commit: Option<String>,
}

impl RunningBuild {
    /// Call this when the process starts. After an update the link that it was
    /// started by leads to the new version, and Herdr may delete the old one.
    ///
    /// `None` for a build that Herdr would not run, such as one by `cargo run`.
    pub fn find() -> Option<Self> {
        Self::at(&std::env::current_exe().ok()?)
    }

    fn at(exe: &Path) -> Option<Self> {
        let exe = exe.canonicalize().ok()?;
        let checkout = exe.ancestors().nth(Path::new(BUILD).iter().count())?;
        if checkout.join(BUILD) != exe {
            return None;
        }
        Some(Self {
            commit: dod::head(checkout),
            checkout: checkout.to_path_buf(),
        })
    }

    /// Whether Herdr has installed another version of the plugin since. Always `false`
    /// for a build that Herdr did not install.
    pub fn is_replaced(&self, herdr: &Herdr) -> Result<bool, HerdrError> {
        let installed = herdr.own_plugin()?;
        Ok(installed.is_some_and(|plugin| self.is_replaced_by(&plugin)))
    }

    fn is_replaced_by(&self, installed: &Plugin) -> bool {
        let source = &installed.source;
        // A linked checkout is not managed by Herdr.
        let managed = source.managed_path.as_ref();
        let Some(checkout) = managed.and_then(|path| path.canonicalize().ok()) else {
            return false;
        };
        // The same version may have been installed once more.
        let same_commit = self.commit.is_some() && self.commit == source.resolved_commit;
        // Herdr puts each installation into a directory of its own:
        // `<plugin>/<installation>/checkout`.
        let plugin = |checkout: &Path| checkout.ancestors().nth(2).map(Path::to_path_buf);
        checkout != self.checkout && !same_commit && plugin(&checkout) == plugin(&self.checkout)
    }
}

#[cfg(test)]
pub(super) mod test_support {
    use super::*;

    use std::process::Command;

    use crate::process;

    /// Put `program` into `checkout`, which is created.
    pub fn build(checkout: &Path, program: &str) -> PathBuf {
        let exe = checkout.join(program);
        std::fs::create_dir_all(exe.parent().expect("directory")).expect("create checkout");
        std::fs::write(&exe, "").expect("write build");
        exe
    }

    /// Install the plugin into `checkout` as Herdr does: a clone at a commit with
    /// `content`, and the build. The same content gives the same commit.
    pub fn install(checkout: &Path, content: &str) -> (RunningBuild, Plugin) {
        let exe = build(checkout, BUILD);
        std::fs::write(checkout.join("content"), content).expect("write content");
        let same = "2026-12-27T00:00:00Z";
        for args in [
            &["init", "-q"][..],
            &["add", "content"],
            &["commit", "-q", "--no-gpg-sign", "-m", "version"],
        ] {
            let done = process::status(
                Command::new("git")
                    .arg("-C")
                    .arg(checkout)
                    .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
                    .args(args)
                    .env("GIT_AUTHOR_DATE", same)
                    .env("GIT_COMMITTER_DATE", same),
            );
            assert!(done.expect("git").success(), "git {args:?}");
        }
        let plugin = serde_json::from_value(serde_json::json!({ "source": {
            "kind": "github",
            "managed_path": checkout,
            "resolved_commit": dod::head(checkout).expect("HEAD"),
        }}));
        let build = RunningBuild::at(&exe).expect("the build that Herdr runs");
        (build, plugin.expect("plugin"))
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{build, install};
    use super::*;

    #[test]
    fn an_installed_build_is_replaced_by_another_version() {
        let dir = tempfile::tempdir().expect("tempdir");
        let plugin = dir.path().join("plugins/maybewaityou.scrum-19b3");
        let old_checkout = plugin.join("7-0/checkout");
        let (old_build, old) = install(&old_checkout, "one");
        let (new_build, new) = install(&plugin.join("8-0/checkout"), "two");
        assert!(!old_build.is_replaced_by(&old));
        assert!(old_build.is_replaced_by(&new));
        assert!(!new_build.is_replaced_by(&new));

        // The plugins directory may be a link, for example into a dotfiles repository.
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(dir.path().join("plugins"), &link).expect("link");
        let linked = |plugin: &Plugin| {
            let mut plugin = plugin.clone();
            let path = plugin.source.managed_path.take().expect("path");
            let path = path.strip_prefix(dir.path().join("plugins")).expect("path");
            plugin.source.managed_path = Some(link.join(path));
            plugin
        };
        assert!(!old_build.is_replaced_by(&linked(&old)));
        assert!(old_build.is_replaced_by(&linked(&new)));

        // The old version is still running when Herdr deletes it.
        std::fs::remove_dir_all(old_checkout).expect("delete the old version");
        assert!(old_build.is_replaced_by(&new));
    }

    #[test]
    fn the_same_commit_in_a_new_directory_is_no_new_version() {
        let dir = tempfile::tempdir().expect("tempdir");
        let plugin = dir.path().join("plugins/maybewaityou.scrum-19b3");
        let (mut build, _) = install(&plugin.join("7-0/checkout"), "one");
        let (_, mut again) = install(&plugin.join("8-0/checkout"), "one");
        let (_, other) = install(&plugin.join("9-0/checkout"), "two");
        assert!(!build.is_replaced_by(&again));
        // An update, and then the way back to the version that is running.
        assert!(build.is_replaced_by(&other));
        assert!(!build.is_replaced_by(&again));

        // Without both commits, only the directory tells.
        let commit = again.source.resolved_commit.take();
        assert!(build.is_replaced_by(&again));
        build.commit = None;
        assert!(build.is_replaced_by(&again));
        again.source.resolved_commit = commit;
        assert!(build.is_replaced_by(&again));
    }

    #[test]
    fn a_development_build_is_never_replaced() {
        let dir = tempfile::tempdir().expect("tempdir");
        let plugin = dir.path().join("plugins/maybewaityou.scrum-19b3");
        let (_, installed) = install(&plugin.join("8-0/checkout"), "two");

        // In a repository of the user, even if it is a release build.
        let (release, _) = install(&dir.path().join("repos/tools/herdr-scrum"), "one");
        assert!(!release.is_replaced_by(&installed));

        // In an installation of the plugin, next to the build that Herdr runs.
        let old = plugin.join("7-0/checkout");
        assert!(install(&old, "one").0.is_replaced_by(&installed));
        for program in [
            "target/debug/herdr-scrum",
            "target/debug/deps/herdr_scrum-a03b9cc1ff7d7509",
            "target/aarch64-apple-darwin/release/herdr-scrum",
            "herdr-scrum",
        ] {
            assert!(RunningBuild::at(&build(&old, program)).is_none());
        }

        // `herdr plugin link`, here of another checkout.
        assert!(!release.is_replaced_by(&Plugin::default()));
    }

    #[test]
    fn herdr_runs_the_build_that_is_recognized() {
        let manifest: toml::Value =
            toml::from_str(include_str!("../../herdr-plugin.toml")).expect("manifest");
        let panes = manifest["panes"].as_array().expect("panes");
        let board = panes
            .iter()
            .find(|pane| pane["id"].as_str() == Some("board"));
        let program = board.expect("board")["command"][0].as_str();
        assert_eq!(program, Some(format!("./{BUILD}").as_str()));
    }
}
