# AGENTS.md

herdr-scrum is a personal Scrum board for agent work: a Rust CLI and TUI, shipped as a Herdr plugin.

## Find the code to change

Before you open files, run `scripts/modules.sh service`: it prints what each module of that layer is for, one per line. Without a layer it covers all of `src`. Each line is the first sentence of the module's `//!` comment, so begin every new file with one.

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

A change is ready for review when all of these pass, as in CI:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --all-targets --locked
```

The tests take about 7 minutes of processor time, and several agents share the machine, so all of this runs once per change, on its last commit. While you work, run only the tests of what you change, such as `cargo test --locked --test integration all_boards::` or `cargo test --locked --bin herdr-scrum service::dod`.

For an item of the board, your brief says when to commit, merge `main`, check and report. Without a brief, commit, then run the three commands.

A Finalizer whose merge of `main` brings new commits runs only this, on the merged commit, each command in the way that its brief says, so that the board knows that it waits for them:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
nice -n 10 cargo test --locked --bin herdr-scrum -- service::dod tui::app
nice -n 10 cargo test --locked --test integration -- received:: docs::
```

The module names are examples. After the merge, `git diff --stat main...HEAD` lists the files of the item. Name exactly these modules:

- those under `src` with a file that the item adds or changes, or that you changed to resolve a conflict;
- those of `tests/integration` with a file that the item adds or changes, or that you changed to resolve a conflict.

Leave a command out if there is no module to name. Do not run all unit tests, the whole integration suite or `item check`: they passed before the report, clippy compiles everything together with the new `main`, and all of them run again before the next item's report and in CI after the push.

## Design rules

- **Vocabulary**: name things in code, UI and docs with the terms in `GLOSSARY.md`, and add new domain terms there.
- **Accountability stays with the human.** Read `docs/adr/` before changing the Facilitator, or anything that moves, orders or accepts items automatically.
- **Status and column**: what shows, lists or counts items goes by `Item::column`, what decides about them goes by `status`. `docs/adr/0006-a-wait-in-review-changes-the-column-only.md` says why.
- **One path per operation**: the CLI and the TUI share guards and side effects through `src/service`. Put new behaviour there, so that both get it.
- **Layers**: `domain` depends on no other layer; `service`, `store`, `herdr` and `hub` never depend on `commands` or `tui`. Only `service` uses `hub`.
- **Hub protocol**: what is sent to the Hub is defined in `docs/protocol.md` of the project herdr-scrum-hub. A change starts there, never here. `src/test_hub.rs` is the stand-in for tests; extend it as the protocol says. It refuses a message about changing a board that is not as in the protocol (`src/test_hub/changes.rs`). Then correct whoever has sent it; `leave_unchecked` is only for a test that sends something wrong on purpose. `src/test_dispatch.rs` gives both unit and integration tests an item that another Machine works on, as the databases of the two computers have it.
- **Schema**: released migrations are frozen. A new version is a file `src/store/migrations/vN.rs` and a line in `versions!` of `src/store/migrations.rs`; `SCHEMA_VERSION` follows from that. "A new version of the database" in `docs/development.md` says how, also for when `main` has taken your number. Decide whether a backup, a restore and a copy for other Machines must carry the new data.
- **Output**: print with `println!` and `eprintln!`, or write to `output::stdout()`. `src/output.rs` makes sure that a command finishes its work even if nobody reads on (`| head -1`).
- **Processes**: start them with the functions of `src/process.rs`, in unit tests as well. The comment on `spawn` explains why, and a test checks it. Unit tests write the programs that they replace with `write_fake` of `src/test_fake.rs`, because macOS takes a quarter of a second for each new executable file. When a tab closes, Herdr ends all that was started in there, so what has to go on is started with `begin_apart`.
- **Write transactions** in the store go through `write_tx`; its comment explains why.
- **Config**: one unknown key invalidates the whole file, so renaming or removing a key breaks existing users. Keep the old name as an alias.
- **Test time**: a new unit test takes at most 1 second on its own, and a new integration test at most 3 seconds. A test that needs longer says in a comment why.

## Keep in step

| When you change | Also update |
|---|---|
| User-visible behaviour | `CHANGELOG.md` under `[Unreleased]`, and its page in the next table |
| CLI commands or flags | `skills/herdr-scrum/SKILL.md` and `skills/herdr-scrum/references/cli.md` |
| TUI text | the Chinese translation in `src/tui/ui/i18n.rs` |
| Agent briefs | both the English and the Chinese version |

`CHANGELOG.md` is merged with `merge=union` (`.gitattributes`), so after a merge, look at the old entries you changed and check that none of them now appears twice.

Each fact has one home among the pages for users. Change it there, and link to it from other pages instead of repeating it. Every page exists twice, as `NAME.md` in English and `NAME.zh-CN.md` in Chinese, with the same structure; change both.

| When the change is about | Update |
|---|---|
| The board on the screen: header, cards, keys, forms, overlays without a page of their own | `docs/board.md` |
| Creating, listing, moving, linking or archiving items; choosing or deleting a board; import, export, backup | `docs/commands.md`, which also has examples of the commands |
| Planning, goals, Definition of Ready, timebox, capacity, Sprint Review, Retrospective | `docs/sprints.md` |
| `standup` and `report`, with their charts on the board | `docs/reports.md` |
| Starting agents, workspace modes, worktree setup, task briefs, messages, status sync, Herdr sessions | `docs/working-with-agents.md` |
| What happens from an agent's report to Done: diff, checks, review, Rework, merge, push, follow-ups | `docs/review-and-merge.md` |
| Connecting computers through the Hub, supported systems, assigning items to machines, sharing a board and changing it from another machine, agents that work on another machine | `docs/machines.md` |
| Reminders, desktop notifications, the background timer | `docs/facilitator-and-notifications.md` |
| A setting | the page of its feature, and its row in the table of `docs/configuration.md`, which `config list` prints: plain text, one sentence. How to find the value of a new one goes into `FIND` of `src/service/settings.rs`. `[ui]` and `[keys]` are explained in `docs/configuration.md` |
| Updating, versions, going back, uninstalling | `docs/updating.md` |
| Building, layout, publishing | `docs/development.md` |
| Installing, the first steps, the most used keys and commands, a new page | `README.md` |

`tests/integration/docs.rs` checks the links, the structure of both languages, and that the README and this table name every page.

## Git

Commit messages are in English and follow Conventional Commits (`feat:`, `fix:`, `docs:`, `refactor:`, `test:`). The body says why.
