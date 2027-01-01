//! `startup`, which Herdr runs when its server starts: it puts the badges of all items back.

use crate::config::Config;
use crate::service::refresh_all_badges;
use crate::store::Store;

/// Startup hook declared in `herdr-plugin.toml`.
///
/// Reapplies workspace/pane metadata badges after the Herdr server restores a
/// session. Failures are best effort: a missing Herdr server must not stop the
/// server from starting.
pub fn run(config: &Config) -> anyhow::Result<()> {
    let store = Store::open_default()?;
    let _ = refresh_all_badges(&store, config);
    Ok(())
}
