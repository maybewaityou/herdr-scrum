//! Whether this process still runs the version that Herdr starts.
//!
//! An update of the plugin does not end what is running. A board that is open
//! goes on with the old version until the user quits it.

use std::path::PathBuf;

use crate::herdr::{Herdr, HerdrError, Plugin};

/// The executable that this process was started from.
#[derive(Debug, Clone)]
pub struct RunningBuild {
    exe: PathBuf,
    /// What it was built from. Only Herdr knows, and only for as long as this is the
    /// installed build, so it is `None` until Herdr has said so.
    commit: Option<String>,
}

impl RunningBuild {
    /// Call this when the process starts. After an update the link that it was
    /// started by leads to the new version, and Herdr may delete the old one.
    pub fn find() -> Option<Self> {
        let exe = std::env::current_exe().and_then(|exe| exe.canonicalize());
        exe.ok().map(|exe| Self { exe, commit: None })
    }

    /// A build in `checkout`, which is created, instead of the one with the tests.
    #[cfg(test)]
    pub fn in_checkout(checkout: &std::path::Path) -> Self {
        let release = checkout.join("target/release");
        std::fs::create_dir_all(&release).expect("create checkout");
        let exe = release.join("herdr-scrum");
        std::fs::write(&exe, "").expect("write build");
        Self {
            exe: exe.canonicalize().expect("path of the build"),
            commit: None,
        }
    }

    /// Whether Herdr has installed another version of the plugin since. Always `false`
    /// for a build that Herdr did not install.
    pub fn is_replaced(&mut self, herdr: &Herdr) -> Result<bool, HerdrError> {
        let installed = herdr.own_plugin()?;
        Ok(installed.is_some_and(|plugin| self.is_replaced_by(&plugin)))
    }

    /// Herdr puts each installation into a directory of its own:
    /// `<plugin>/<installation>/checkout`.
    fn is_replaced_by(&mut self, installed: &Plugin) -> bool {
        let source = &installed.source;
        // A linked checkout is not managed by Herdr.
        let managed = source.managed_path.as_ref();
        let Some(checkout) = managed.and_then(|path| path.canonicalize().ok()) else {
            return false;
        };
        if self.exe.starts_with(&checkout) {
            self.commit.clone_from(&source.resolved_commit);
            return false;
        }
        // The same version, installed once more.
        if self.commit.is_some() && self.commit == source.resolved_commit {
            return false;
        }
        let installations = checkout.ancestors().nth(2);
        installations.is_some_and(|dir| self.exe.starts_with(dir))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::path::Path;

    use crate::herdr::PluginSource;

    fn installed_in(checkout: &Path, commit: Option<&str>) -> Plugin {
        Plugin {
            source: PluginSource {
                managed_path: Some(checkout.to_path_buf()),
                resolved_commit: commit.map(str::to_string),
            },
        }
    }

    #[test]
    fn an_installed_build_is_replaced_by_another_version() {
        let dir = tempfile::tempdir().expect("tempdir");
        let plugin = dir.path().join("plugins/maybewaityou.scrum-19b3");
        let (old, new) = (plugin.join("7-0/checkout"), plugin.join("8-0/checkout"));
        let mut old_build = RunningBuild::in_checkout(&old);
        let mut new_build = RunningBuild::in_checkout(&new);
        let (before, after) = (
            installed_in(&old, Some("c81e7fd")),
            installed_in(&new, Some("ebe3750")),
        );

        assert!(!old_build.is_replaced_by(&before));
        assert!(old_build.is_replaced_by(&after));
        assert!(!new_build.is_replaced_by(&after));

        // The plugins directory may be a link, for example into a dotfiles repository.
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(dir.path().join("plugins"), &link).expect("link");
        let linked = |path: &Path| link.join(path.strip_prefix(plugin.parent().unwrap()).unwrap());
        assert!(!old_build.is_replaced_by(&installed_in(&linked(&old), Some("c81e7fd"))));
        assert!(old_build.is_replaced_by(&installed_in(&linked(&new), Some("ebe3750"))));

        // The old version is still running when Herdr deletes it.
        std::fs::remove_dir_all(old.parent().unwrap()).expect("delete the old version");
        assert!(old_build.is_replaced_by(&after));
    }

    #[test]
    fn the_same_commit_in_a_new_directory_is_no_new_version() {
        let dir = tempfile::tempdir().expect("tempdir");
        let plugin = dir.path().join("plugins/maybewaityou.scrum-19b3");
        let [first, second, third] = ["7-0", "8-0", "9-0"].map(|installation| {
            let checkout = plugin.join(installation).join("checkout");
            (RunningBuild::in_checkout(&checkout), checkout)
        });
        let (mut build, checkout) = first;
        assert!(!build.is_replaced_by(&installed_in(&checkout, Some("c81e7fd"))));
        assert!(!build.is_replaced_by(&installed_in(&second.1, Some("c81e7fd"))));
        // An update, and then the way back to the version that is running.
        assert!(build.is_replaced_by(&installed_in(&third.1, Some("ebe3750"))));
        assert!(!build.is_replaced_by(&installed_in(&second.1, Some("c81e7fd"))));

        // Without both commits, only the directory tells.
        assert!(build.is_replaced_by(&installed_in(&second.1, None)));
        let mut unknown = RunningBuild::in_checkout(&checkout);
        assert!(unknown.is_replaced_by(&installed_in(&second.1, Some("c81e7fd"))));
        assert!(!unknown.is_replaced_by(&installed_in(&checkout, None)));
        assert!(unknown.is_replaced_by(&installed_in(&second.1, None)));
    }

    #[test]
    fn a_development_build_is_never_replaced() {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = dir.path().join("repos/tools/herdr-scrum");
        let mut build = RunningBuild::in_checkout(&repo);
        let installed = dir
            .path()
            .join("plugins/maybewaityou.scrum-19b3/8-0/checkout");
        RunningBuild::in_checkout(&installed);

        assert!(!build.is_replaced_by(&installed_in(&installed, Some("ebe3750"))));
        // `herdr plugin link`, here of another checkout.
        assert!(!build.is_replaced_by(&Plugin::default()));
    }
}
