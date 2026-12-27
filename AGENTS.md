# AGENTS.md

herdr-scrum is a personal Scrum board for agent work: a Rust CLI and TUI, shipped as a Herdr plugin.

## Protect the live board

The default database is the user's real board. A debug build (`cargo run`) refuses to open it, so give it a throwaway one:

```bash
T=$(mktemp -d) && mkdir "$T/state" "$T/config"
HERDR_PLUGIN_STATE_DIR="$T/state" HERDR_PLUGIN_CONFIG_DIR="$T/config" cargo run -- item new "probe"
```

Release builds have no such guard. Set both variables yourself for `cargo run --release`, `target/release/herdr-scrum` and `scripts/seed-demo.sh`, whose `--reset` wipes the database. A development build that opens the real database migrates its schema, and the installed release may be older.

`watch install` registers a real job with launchd or systemd, even for a throwaway database. Run `watch uninstall` with the same two variables before you delete the directory. Integration tests put stand-ins for `launchctl` and `systemctl` on `PATH`.

`HERDR_BIN_PATH` replaces the `herdr` binary. Integration tests point it at the fake in `tests/integration/common.rs`; do the same for any command that starts agents.

## Checks

A change is finished when all of these pass, as in CI:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --all-targets --locked
```

CI also builds with Rust 1.89, the minimum version, so use only APIs that exist there.

## Design rules

- **Vocabulary**: name things in code, UI and docs with the terms in `GLOSSARY.md`, and add new domain terms there.
- **Accountability stays with the human.** Read `docs/adr/` before changing the Facilitator, or anything that moves, orders or accepts items automatically.
- **One path per operation**: the CLI and the TUI share guards and side effects through `src/service`. Put new behaviour there, so that both get it.
- **Layers**: `domain` depends on no other layer; `service`, `store` and `herdr` never depend on `commands` or `tui`.
- **Schema**: released migrations are frozen. Add a version in `src/store/migrations.rs`, raise `SCHEMA_VERSION`, and decide whether backup and restore must carry the new data.
- **Write transactions** in the store go through `write_tx`; its comment explains why.
- **Config**: one unknown key invalidates the whole file, so renaming or removing a key breaks existing users. Keep the old name as an alias.

## Keep in step

| When you change | Also update |
|---|---|
| User-visible behaviour | `CHANGELOG.md` under `[Unreleased]`, `README.md` and `README.zh-CN.md` |
| CLI commands or flags | `skills/herdr-scrum/SKILL.md` and `skills/herdr-scrum/references/cli.md` |
| TUI text | the Chinese translation in `src/tui/ui/i18n.rs` |
| Agent briefs | both the English and the Chinese version |

## Git

Commit messages are in English and follow Conventional Commits (`feat:`, `fix:`, `docs:`, `refactor:`, `test:`). The body says why.
