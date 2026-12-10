/// Startup hook declared in `herdr-plugin.toml`.
///
/// M3 will use this hook to reapply workspace/pane metadata badges after the
/// Herdr server restores a session. For now it is intentionally a no-op so the
/// plugin can be linked and tested end to end.
pub fn run() -> anyhow::Result<()> {
    Ok(())
}
