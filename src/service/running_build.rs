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
}

impl RunningBuild {
    /// Call this when the process starts. After an update the link that it was
    /// started by leads to the new version, and Herdr may delete the old one.
    pub fn find() -> Option<Self> {
        let exe = std::env::current_exe().and_then(|exe| exe.canonicalize());
        exe.ok().map(|exe| Self { exe })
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
        }
    }

    /// Whether Herdr has installed the plugin again since, normally as an update.
    /// Always `false` for a build that Herdr did not install.
    pub fn is_replaced(&self, herdr: &Herdr) -> Result<bool, HerdrError> {
        let installed = herdr.own_plugin()?;
        Ok(installed.is_some_and(|plugin| self.is_replaced_by(&plugin)))
    }

    /// Herdr puts each installation into a directory of its own:
    /// `<plugin>/<installation>/checkout`.
    fn is_replaced_by(&self, installed: &Plugin) -> bool {
        // A linked checkout is not managed by Herdr.
        let managed = installed.source.managed_path.as_ref();
        let Some(checkout) = managed.and_then(|path| path.canonicalize().ok()) else {
            return false;
        };
        let installations = checkout.ancestors().nth(2);
        installations.is_some_and(|dir| self.exe.starts_with(dir))
            && !self.exe.starts_with(&checkout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::path::Path;

    use crate::herdr::PluginSource;

    fn installed_in(checkout: &Path) -> Plugin {
        Plugin {
            source: PluginSource {
                managed_path: Some(checkout.to_path_buf()),
            },
        }
    }

    #[test]
    fn only_another_installation_replaces_an_installed_build() {
        let dir = tempfile::tempdir().expect("tempdir");
        let plugin = dir.path().join("plugins/maybewaityou.scrum-19b3");
        let (old, new) = (plugin.join("7-0/checkout"), plugin.join("8-0/checkout"));
        let (old_build, new_build) = (
            RunningBuild::in_checkout(&old),
            RunningBuild::in_checkout(&new),
        );

        assert!(!old_build.is_replaced_by(&installed_in(&old)));
        assert!(old_build.is_replaced_by(&installed_in(&new)));
        assert!(!new_build.is_replaced_by(&installed_in(&new)));

        // The plugins directory may be a link, for example into a dotfiles repository.
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(dir.path().join("plugins"), &link).expect("link");
        let linked = |path: &Path| link.join(path.strip_prefix(plugin.parent().unwrap()).unwrap());
        assert!(!old_build.is_replaced_by(&installed_in(&linked(&old))));
        assert!(old_build.is_replaced_by(&installed_in(&linked(&new))));

        // The old version is still running when Herdr deletes it.
        std::fs::remove_dir_all(old.parent().unwrap()).expect("delete the old version");
        assert!(old_build.is_replaced_by(&installed_in(&new)));
    }

    #[test]
    fn a_development_build_is_never_replaced() {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = dir.path().join("repos/tools/herdr-scrum");
        let build = RunningBuild::in_checkout(&repo);
        let installed = dir
            .path()
            .join("plugins/maybewaityou.scrum-19b3/8-0/checkout");
        RunningBuild::in_checkout(&installed);

        assert!(!build.is_replaced_by(&installed_in(&installed)));
        // `herdr plugin link`, here of another checkout.
        assert!(!build.is_replaced_by(&Plugin::default()));
    }
}
