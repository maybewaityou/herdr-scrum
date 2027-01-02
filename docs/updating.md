# Updating and going back

[← README](../README.md) · **English** | [简体中文](updating.zh-CN.md)

## Update

`herdr plugin update` upgrades the plugins that were installed from GitHub. Every `herdr
plugin update` installs into a new directory and then moves the
[link to the CLI](../README.md#install) along. The
[background timer](facilitator-and-notifications.md#background-timer) and the
[live connection](facilitator-and-notifications.md#live-connection) follow an update as
well. Herdr builds each version from source; there is no option to skip that.

To see whether an update has arrived, run `herdr-scrum --version`. It shows the commit
that the build was made from, such as `herdr-scrum 0.6.0 (6f2e672)`, and `doctor` starts
with the same line. `herdr plugin list` shows the commit that Herdr installed. A build
from sources without Git information shows only the number, and a debug build shows
`(debug)` instead of the commit.

A plugin update does not restart a board that is open; it goes on with the old
version. From its next refresh on, the frame below the status line says that there
is a new version: press `q` and open the board again when nothing in it is
unfinished. The shortcut alone only moves the old one. A board of version 0.3.0 or older
does not say so.

If the new version changes the database, as 0.6.0 does, close every board and stop every
`herdr-scrum sync --watch` before you update, because the old version may not work with
the new database.

## Go back to an older version

A new version may change the database schema, and an older version may not work
with the result. The first command of the new version therefore backs up the
database before it upgrades it. If the backup fails, for example because the disk
is full, the database stays as it is and the command says why.

The backups are complete SQLite files next to `scrum.db` in the state directory
(`herdr-scrum doctor` prints its path). `scrum-v80-20270102-153000.db` has schema
v80 and was made on 2027-01-02 at 15:30:00 UTC. The newest three are kept; rename
one to keep it for longer. The [changelog](../CHANGELOG.md) says which release
introduced which schema.

To go back, for example to 0.5.0 with schema v80:

1. Close the board, stop every `herdr-scrum sync --watch` and run
   `herdr-scrum watch uninstall`: the background timer would upgrade the database
   again within a minute. Let no agent use the board until you are done.
2. Install the old version first. The new one would upgrade the backup again:

   ```bash
   herdr plugin install maybewaityou/herdr-scrum --ref v0.5.0 --yes
   ```

3. Put the backup in place of the database. `scrum.db-wal` and `scrum.db-shm`
   belong to the upgraded database and have to go with it. Only `scrum.db`,
   `scrum.db-wal` and `scrum.db-shm` move, the last two only when they exist, so a
   backup renamed to a name that starts with `scrum.db`, such as `scrum.db.bak`,
   stays where it is. Put the name of your backup in the second line and run all lines
   as one command. It stops at the first one that fails, so the backup is only copied
   once the upgraded database is out of its way:

   ```bash
   cd ~/.local/state/herdr/plugins/maybewaityou.scrum &&
     backup=scrum-v80-20270102-153000.db &&
     ls "$backup" &&
     upgraded=$(mktemp -d upgraded-XXXXXX) &&
     { [ ! -e scrum.db-wal ] || mv scrum.db-wal "$upgraded/"; } &&
     { [ ! -e scrum.db-shm ] || mv scrum.db-shm "$upgraded/"; } &&
     mv scrum.db "$upgraded/" &&
     cp "$backup" scrum.db
   ```

   If it stops before the first `mv`, for example because the backup is missing
   or `mktemp` fails, nothing has moved: fix the cause and run it again. If it
   stops at a `mv` or at `cp`, do not run it again right away: the next run makes
   another `upgraded-*` directory, and what the failed run moved would be in two
   places. Run these lines to move back what the newest `upgraded-*` directory
   (the one the failed run made) holds, and then run the command above again. A
   `scrum.db` that the failed `cp` left behind is removed first, because the
   moved original is in that directory. If the directory is empty, these lines
   only remove it:

   ```bash
   cd ~/.local/state/herdr/plugins/maybewaityou.scrum &&
     upgraded=$(ls -dt upgraded-* | head -1) &&
     [ -n "$upgraded" ] &&
     { [ ! -e "$upgraded/scrum.db" ] || rm -f scrum.db; } &&
     { rmdir "$upgraded" 2>/dev/null || { mv "$upgraded"/* . && rmdir "$upgraded"; }; }
   ```

4. Remove the settings that the old version does not know from
   [`config.toml`](configuration.md). Each command warns as long as there is one, names
   it, and ignores the whole file. 0.5.0 does not know `may_change` in `[machines.<name>]`, nor
   `[agent_tests]`. Do this before you open the board or run `herdr-scrum watch install`:
   until the file is corrected, 0.5.0 [pauses the steps that run by themselves and depend on
   the settings](configuration.md#the-file), and uses the built-in defaults for the rest. 0.4.0 and older versions do not wait, but go
   on with the built-in defaults in the background as well.

Changes made after the upgrade are only in the new directory, such as `upgraded-k3Xw9q`.
Each time you run the command, it makes another one and leaves the earlier ones alone.
Delete them once you no longer need what is in there.

## Uninstall

Before you uninstall the plugin, remove the
[background timer](facilitator-and-notifications.md#background-timer) with `herdr-scrum
watch uninstall`. If this computer is connected to a [hub](machines.md#remove-a-machine), run
`herdr-scrum hub disconnect` as well.
