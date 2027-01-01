//! `startup`, which Herdr runs when its server starts: it puts the badges of all items back.

use crate::config::Config;
use crate::herdr::Herdr;
use crate::service::{recognize, refresh_all_badges};
use crate::store::Store;

/// Startup hook declared in `herdr-plugin.toml`.
///
/// Reapplies workspace/pane metadata badges after the Herdr server restores a
/// session. Failures are best effort: a missing Herdr server must not stop the
/// server from starting.
pub fn run(config: &Config) -> anyhow::Result<()> {
    let mut store = Store::open_default()?;
    // Before anybody can open a workspace that gets the id of one that has closed.
    if recognize(&mut store, &Herdr::new()).is_err() {
        // The badges could go to somebody else's.
        return Ok(());
    }
    let _ = refresh_all_badges(&store, config);
    Ok(())
}
