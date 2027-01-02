# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project
intends to follow [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- `⋯ More` in the last line of the board, where a narrow window has no room for every hint: a click or
  tap on it lists [all that you can do now](https://github.com/maybewaityou/herdr-scrum/blob/main/docs/board.md#more-hints-than-fit),
  one line for each key, and a tap on a line is that key. So everything that the hints offer, such as
  `w Rework` and `d Accept`, can be reached without a keyboard from 34 columns on. It takes the place
  of `q Quit`, which cannot be clicked; the key still quits. The planner, the Sprint Review, the
  Retrospective, the follow-ups, the standup and the details of an item have it as well if they would
  leave something out, and then another hint can move into the list, such as `w Write` in the
  Retrospective in 40 columns.

### Changed

- On the board of another machine, the answer of the main machine now usually comes within a second
  instead of two or three, if both computers have the live connection. `f` to an agent on
  another machine, messages, dispatches and reports take the same way and are faster as well.
  After a quiet time the live connection now asks the hub up to five times in a row with only 0.2
  seconds in between. As long as something keeps happening, it still asks no more than 60 times a
  minute. It needs the new version on both computers, but no new hub.

### Fixed

- On the board of another machine, a refusal that the main machine sends no longer shows `0m` or
  `0秒` for less than a minute: it counts the actual seconds, such as `20s` in English and `20秒`
  in Chinese, as do offline reasons. A minute and more reads as before, and a `0m` from an older
  main machine still shows in the language of the board. The CLI and `--json` now count seconds
  wherever they used to say `0m`, such as in the refusal, its event note, `item show` while an
  agent is starting, and `hub status`; messages to the Hub keep their format, which older
  machines can read.
- On the board of another machine, an item that you edit twice in a row no longer says that others
  have changed it too. The main machine can answer before the next copy is there; the second edit, in
  the editor or in the form, now begins with what you have just saved instead of the old copy. What
  somebody else changes in between still shows both texts. If they change it back, the next copy ends
  that; so far it stayed until the field had yet another value. What you wrote is also no longer lost
  if it is the same as in the old copy and could not be sent. If you open the board again before the
  copy with your last edit is there, `e` says so instead of beginning with the old text. The answers
  of the main machine now say from which copy on they are in it; with an older main machine, you may
  be asked once more which of two texts you want.

## [0.6.0] - 2027-01-02

What is new since 0.5.0, in short:

- **Change a board from another computer.** With `[machines.NAME] may_change = true` in the
  `config.toml` of the main machine, the computer NAME can accept, return, move, block, edit, create
  and archive items on the shared board, with the same keys. It is off for every machine, and starting
  agents or writing to them, pushing, starting or closing a sprint, settings and `--force` [stay with
  the main machine](https://github.com/maybewaityou/herdr-scrum/blob/main/docs/machines.md#which-machines-may-change-a-board).
- **Write long texts on the board.** A tap on a description, a reason, a message or `e Edit` in the
  Retrospective opens [a text box](https://github.com/maybewaityou/herdr-scrum/blob/main/docs/board.md#the-text-box)
  of several lines, so a tablet without a keyboard is enough. Whole items can be edited there as well:
  tap `e Edit`, then `[ Edit on the board ]`.
- **Tap what you see.** Every hint in the last line that names a single key, such as `s Start`, can be
  clicked or tapped, and every question has buttons for its answers. Only `Quit` cannot, because
  without a keyboard nothing brings you back to the board.
- **Columns that fit.** A window that is too narrow for all columns shows only those that have room,
  instead of cutting the keys of the cards. `h` and `l`, or a tap on `‹` and `›` beside the columns,
  lead to the others.
- **See every setting.** `herdr-scrum config list` shows what each setting can be, its default and its
  value now, and `herdr-scrum config template` prints what a new `config.toml` starts with. The new
  `[agent_tests] max_mins` sets how long the board waits for a command that an agent runs in the
  background (60 minutes by default).
- **Merges that changed more.** If a merge commit also changes files that had no conflict, the history
  and the details of the item name these files and the Git command that shows them. The item is merged
  as before; this needs Git 2.38 or newer.
- **Fixes for agents, branches and documents.** A message or a Rework no longer goes to another agent
  that has taken the name or the pane of the item's own, and a Base Branch such as `origin/main` or a
  tag works in more places. A Sprint Review or Retrospective that cannot be written leaves the board
  as it was, and a board in Chinese translates many durations and notices that were still in English.
- **When you update: the database changes.** Quit every board and stop every `sync --watch` before the
  update; the first command after it moves the database from schema v80 to v82 and backs it up before.
  [Updating and going back](https://github.com/maybewaityou/herdr-scrum/blob/main/docs/updating.md)
  says how to return to 0.5.0 with that backup.
- **When you update: all computers first, then `may_change`.** Update every computer that shares a
  board before you set it: 0.5.0 rejects a whole `config.toml` that has `may_change` or
  `[agent_tests]`, and cannot open the copies of a board that 0.6.0 makes.
- **When you update: some clicks do something else.** A click on a hint asks first if `Ctrl-Z` cannot
  take back what its key does at once or if it opens your editor, and so do two clicks in the list of
  the columns, which used to accept an item without a question. A click or double click on a long text
  in a form opens the text box, no longer your editor; the keys do what they did before.

### Added

- `herdr-scrum config list` shows every setting: what it can be, its default, what it is now, and
  whether that is the default, from `config.toml` or from `[boards.<slug>]` (with `--board`). A name
  such as `machines` or `review.auto` lists only that section or setting, and for machines, agents
  and boards it also lists what you have set for each. If something else counts than what is
  written, such as a number that is too large, it shows both. The descriptions are in the language of
  the board; `--json` has the same fields in every language. If the file cannot be read, it says why
  and in which line, still lists the settings with their defaults, and fails.
- `herdr-scrum config template` prints what a new `config.toml` starts with, such as the list of the
  colours for machines. Until now only those who had no file yet saw it.
- A merge commit that also changes files without a conflict is no longer merged unnoticed. Since only
  accepted commits are merged, such a commit could still bring in something else. `item finalize
  finish` now makes every merge commit that is newer than the acceptance again in memory and compares
  the two. The item is merged as before; its history, the details on the board, `item finalize show`
  and `extra_changes` in `item show --json` name the commit, up to eight files and the Git command
  that shows them. Nobody is notified, because most of these changes are in order. This needs Git 2.38
  or newer, and `doctor` says so if yours is older. See [Accept and
  merge](https://github.com/maybewaityou/herdr-scrum/blob/main/docs/review-and-merge.md#extra-changes).
- `[agent_tests] max_mins` sets how many minutes the board waits for a command that an agent runs
  in the background with `item test`, `item review test` or `item finalize test` (default 60,
  from 1 to 1440). The setting of the machine that runs the command counts, and a command that
  already runs follows the setting as it is read now, without a restart. Other values are refused
  with the allowed range. `doctor` shows a value other than the default, and the task briefs name
  it when it is not the default.
- Every hint in the last line of the board that names a single key can be clicked or tapped, which is
  the same as pressing that key, also one that you have chosen under `[keys]`. So far only
  `M Machines` could. It works in every overlay as well, so that whatever opens with a tap also closes
  with one; if you have entered something there, the first tap only asks whether to discard it.
  `Quit` cannot be clicked, because without a keyboard nothing brings you back to the board.
  [The page about the board](https://github.com/maybewaityou/herdr-scrum/blob/main/docs/board.md#hints-in-the-last-line)
  has the rules.
- A text of several lines can be written on the board itself: a click or tap on the description or the
  acceptance criteria of a new item, or on the reason of a rework, opens the text box over the form.
  The cursor goes where you tap, text and pastes go in there, and Enter begins a new line, so a tablet
  without a keyboard is enough. `[ Done ]` goes back to the form, `[ Open in editor ]` goes on in your
  editor and `[ Discard ]` asks first if you have changed something. What you write is saved every
  second, in case the board ends. Until now these clicks led to your editor. Enter on the field still
  does, and you can still type right into it. The notes of the Retrospective open there as well, with
  a click on `e Edit`, or on `w Write` if nobody has edited the draft of the planner yet; the keys
  still open your editor. A click or tap on a message to an agent, on the reason when you block an
  item, on the note when you unblock it or on what you write to the sprint planner opens the text box
  too, and so does `[ Edit text ]` below it; so far, these could only be changed at their end. You
  still type right into them, and Enter still sends them. [The text
  box](https://github.com/maybewaityou/herdr-scrum/blob/main/docs/board.md#the-text-box) also works
  on the board of another machine and in windows of 34 by 12 cells.
- Notes of a Retrospective that are not written yet can be discarded, with `x` or a tap on
  `[ Discard notes ]`. It asks first, and then shows the notes of the document. Until now, whoever had
  chosen to keep a document that exists had to delete all of their notes to see what it says. See
  [Retrospective](https://github.com/maybewaityou/herdr-scrum/blob/main/docs/sprints.md#retrospective).
- An item can be edited on the board itself: the question after a click or tap on `e Edit` now has
  `[ Edit on the board ]` too. It opens the form of a new item with the title, kind, priority, points,
  difficulty, labels, description and acceptance criteria that the item has. Saving does the same as
  the editor: only what you have changed is written, and a field that somebody else has changed
  meanwhile is not replaced unseen. What is not saved yet is kept, and the editor and the form go on
  with the same text. It works on the board of another machine as well. The details of an item
  (`Enter`, or a double click) now have `e Edit` too, so that a tap gets there in every window and for
  every item. The key `e` on the board and `item edit` open your editor as before. See [Edit an item
  on the board](https://github.com/maybewaityou/herdr-scrum/blob/main/docs/board.md#edit-an-item-on-the-board).
- Every question of the board has buttons for its answers, such as `[ Accept ]` and `[ No ]`. Taking
  an item back from another machine, which only `y` could do, is one of them.
- `[machines.NAME] may_change = true` in the `config.toml` of a main machine lets that other machine
  ask it to change its boards: to accept, return, move, block, unblock, edit, create, archive and
  restore items, and to change their sprint, place and dependencies. The main machine does it by its
  own rules, as if you had done it there, and the history of the item says `from` which machine it
  came; `from_machine` in `item show --json` has the real name. Nobody can start an agent, push,
  change settings or use `--force` that way, and an item that is moved to Review like this gets no
  Automatic Review. It is off for every machine, and neither the hub nor
  another machine can switch it on. `hub status`, `doctor` and `config list` show the setting. See
  [Which machines may change a
  board](https://github.com/maybewaityou/herdr-scrum/blob/main/docs/machines.md#which-machines-may-change-a-board).
- On a machine with that setting, the header of the shared board says `editable` instead of
  `read-only`, and these keys work as on the main machine, as do clicks on their hints: accept `d`,
  move `m`, block `b`, unblock `u`, sprint `P`, place `[` `]`, archive `A` and dependencies `a`. The
  card says `sent to mac…` until there is an answer, and moves with the next copy. The item stays
  selected then, unless you have gone to another one meanwhile. If the main machine is offline,
  nothing is sent; if the item has changed meanwhile, the board says how it is now. It takes one item at a time, and `Ctrl-Z` takes nothing back there. Both machines need this
  version: with an older main machine the board stays read-only and says so.
- New items `n`, edits `e` and returning for Rework `w` work there as well. What you write, in a form
  or in the editor of that machine, is kept until the main machine has it, whether that is offline,
  says no or does not answer. If somebody else has changed the same field since you began, the board
  shows both texts, and you send yours, go on with it or discard it. A new item that got no answer is
  not sent again before a copy shows whether it was created.
- `item edit KEY --base-branch BRANCH` records the Base Branch of an item, and
  `--clear-base-branch` forgets it so the setting applies again. The item's branch and the work on
  it stay; the next start or dispatch continues from the new Base Branch.

### Changed

- The [table of all
  settings](https://github.com/maybewaityou/herdr-scrum/blob/main/docs/configuration.md#all-settings)
  in the documentation has a row for each setting, with what it can be and its default. `config list`
  prints the same descriptions.
- A window that is too narrow for all columns shows only those that have room, instead of cutting
  the keys of the cards to `S-…` and the numbers out of the column titles. The selected column is
  always among them, and they move only as far as it takes to show it, with `h` and `l`, `y`, the
  filter and clicks alike. `‹` and `›` beside the columns lead to the hidden ones with one tap, so a
  tablet needs no keyboard for that, and the line above the columns names them and their number of
  items. With six columns and keys such as `S-372`, this begins below 54 cells; wider windows look
  as before. An expanded column keeps only the neighbours that have room.
  [More](https://github.com/maybewaityou/herdr-scrum/blob/main/docs/board.md#columns-in-a-narrow-window).
- A click on a hint asks first if its key acts at once and `Ctrl-Z` cannot take that back, for example
  to accept an item, start an agent or archive the marked items. The keyboard asks no more than
  before.
- Two clicks on an entry in the list of the columns ask the same as the hint there, for example before
  they accept an item. So far they did it at once.
- A click that opens your editor asks first and names the editor, for example on `e Edit` and on
  `[ Open in editor ]`. Without a keyboard you can neither save in an editor such as Neovim nor leave
  it, so the board did not come back. The keys open it at once, as before.
- A second quick click is never the answer to a question that the first one has opened, wherever it
  is.
- Notes of a Retrospective that no document has yet are still there after the board has ended, also
  without a warning: `T` brings them back until `w` has written them. So far they were gone once you
  quit. A narrow window now shows `e Edit` and `w Write` there before `d Draft`. A draft of the planner
  is saved as soon as it arrives, also while you write in the text box, edit the notes or the text of
  a form in your editor, or look at another board.

### Fixed

- If your editor cannot be opened, for example because `$EDITOR` is wrong, the form for a new item, the
  one that edits an item, the one for a rework and the Retrospective say so themselves. So far only the
  status line did, which they cover in a narrow window.
- On the board, how long a machine has been offline or away is counted in seconds during the first
  minute instead of `0m` or `0分钟`: in the question that takes an item back from a machine that
  is offline, in the hints that an item cannot be started on a machine that is away, and while an
  item is starting on another machine. The English board keeps its wording.
- On a board in Chinese, a machine whose name is that of a status or a difficulty, such as `ready`,
  `review`, `done` or `hard`, keeps its name in the messages that another machine sends about a
  change, and is no longer shown as `就绪` or `困难`. The sentences and notices that herdr-scrum
  writes, such as refusals, errors and the notices of Automatic Review, are shown in Chinese there
  as well, and notes in the history that have no template are translated where the board knows
  them; what Git, an agent or a human wrote stays as it is.
- In the history of a board in Chinese, an `escalated` event says how long the item has stayed,
  blocked or waited for approval in the units of the board, such as `在“进行中”已停留 2天` or
  `阻塞已持续 5小时`, also for events that were already recorded. The details panel now shows the
  notes of `escalated` events; the database, the CLI and `--json` keep the English text.
- In the history of a board in Chinese, an item that was taken back from a machine that had been
  offline said how long in English, as in `它已离线 21m`. It now says `21分钟` like the header, for
  events that were already in the history too; the CLI and `--json` still write `21m`. The reasons
  that another machine sends when a machine is away or offline also translate their duration, such
  as `3小时` instead of `3h`.
- In the machine list (`M`), the time without contact to the hub is written in seconds during the
  first minute, as in the header, instead of `0m` or `0分钟`.
- In the first minute after the hub or a machine was gone, the board said `hub out of reach for 0m`
  or `offline 0m`. Now it counts the seconds, such as `offline 12s`.
- When a key could not reach a machine, the status line of a board in Chinese did not translate for
  how long that had been offline: `已离线 2m`. It now says `2分钟` like the header, and in both
  languages it has the same unit as there, such as `3h` instead of `3h 20m`.
- On the board of another machine, the dialog that shows what somebody else changed in the same
  fields now writes every value as the cards and the details do, in both languages: `fix` and
  `▲ hard`, `P2`, `3pt` and `90 min`, the alias of a machine, the date, and `(nothing)` for a value
  that is empty.
- An edit that comes too late because the item was archived now says to restore it first, and that
  `e` goes on with what you wrote afterwards; the details of the unsaved text say the same. After
  restoring the item, `e` still opens the text that was kept.
- If you send your text from the dialog that shows both, and it is not saved for another reason, such
  as that the item was archived meanwhile, the board says so and how to go on. Before, the same
  dialog came back without the reason.
- The hints that say how to restore an archived item, in the status line and in the details, name the
  keys that you have set for `mark` and `archive` under `[keys]`. They always said `Space · A`.
- On the board of another machine in Chinese, the reason of the unsaved text in the details names
  the fields that changed meanwhile in Chinese, as the conflict dialog and the status line do; the
  English text stays as it is. A machine that has the name of a field, such as `title`, keeps its
  name in the messages there. A Rework form that is still open when the item was archived on the
  main machine now says to keep it open, to restore the item there, and to send the reason again
  with `[ Return for rework ]`.
- The header of a joined board in a narrow window says `read-only` or `editable` before it gives up
  the days left, in a shorter form if it must, such as `read-only · offline 5m` or
  `editable · not updated`. The warning does not disappear when the main machine is offline or the
  copy is stale, and the board looks as before at 80 columns and wider.
- `hub status` said `no base branch to send: there is no branch origin/main here` when
  `[worktree] base_branch` named a remote-tracking branch or a tag, without saying what to set.
  It now gives the same message as dispatching: set `[worktree] base_branch` to the local branch
  to follow, or to another local branch when the branch does not exist.
- A Base Branch written as a revision such as `main~1` or `main^{commit}` was taken for a local
  branch, because `git rev-parse refs/heads/...` resolves it. Dispatching and the Start Queue now
  check that the branch really exists (`git show-ref --verify`), so they refuse it with what to
  set instead of sending an invalid branch name.
- Dispatching an item that was started from a remote-tracking branch or a tag and whose branch
  still exists refused with only the advice to change `[worktree] base_branch`, which did not
  apply to it. The refusal now says that the item still records its first Base Branch while its
  branch exists, and gives the command `herdr-scrum item edit KEY --base-branch BRANCH` to keep
  the work on that branch and continue from the local branch. The CLI and the board say the same
  thing, in English and Chinese.
- `herdr-scrum config list --board` now reads the settings of a joined board under the slug it has on
  this computer or the one it has on its main machine, as an item dispatched there does: the value
  under its own slug here wins when both set it, and the list names the section that it read.
- `retro write` and `sprint review` now write the whole document to a temporary file before they commit
  the new items and the held record on the board, and only rename it into place at the end, so a
  document that cannot be written leaves the board as it was even when the disk is full. If the final
  rename or direct write fails and the board changes cannot be taken back, the command and the board
  report both reasons and what stayed on the board; notes written on the board are kept. Long messages
  in the board's Sprint Review and Retrospective overlays wrap and scroll with the document, so both
  reasons and everything left on the board can be read in full. Any new message returns the overlay to
  the top, so it is visible however far the text was scrolled.
- In the board's standup overlay (`t`), a long message such as `wrote` with an absolute path or the
  reason a write failed wraps at the top of the report and scrolls with it, so it can be read in full
  in a small window; a message that fits on one line stays centered in the footer line as before.
- When the board cannot rebuild the Sprint Review after you add feedback, it now says both whether the
  feedback was saved or why it was not, and why the rebuild failed, instead of only `refresh: …`.
- PgUp and PgDn scroll the board's Sprint Review while you type feedback, as in the forms, so a long
  reason why the feedback was not saved can be read in a small window without the wheel or a finger.
- The notes of a GitHub release, printed by `scripts/release-notes.sh`, link to the files
  of the repository under the tag of the version instead of relative paths, so that they
  open on the release page.
- Preparing the next item of the Merge Queue ahead (`[finalize] prepare_ahead`) and bringing
  saved progress back after `item take-back` prefixed the Base Branch with `refs/heads/`, so a
  Base Branch such as `origin/main` or a tag never resolved: the next item was not prepared, and
  progress that was already merged there was put on the branch again. Sharing or joining a board
  looked for the first commit of such a Base Branch the same way. All of them now resolve the
  Base Branch as Git does.
- Dispatching an item to another Machine prefixed its Base Branch with `refs/heads/` when it
  packed the commits, so a Base Branch such as `origin/main` or a tag failed after the dispatch
  was under way. Another Machine follows the Base Branch as a local branch: if it is a
  remote-tracking branch or a tag, the dispatch is now refused before anything is sent, with a
  message to set `[worktree] base_branch` to the local branch to follow; an item in the Start
  Queue leaves the queue once, with the same reason, and is not tried again.
- The command in [Updating and going back](docs/updating.md#go-back-to-an-older-version)
  that puts a backup in place of the database now moves only `scrum.db`, `scrum.db-wal`
  and `scrum.db-shm`, and the last two only when they exist. A backup renamed to a name
  that starts with `scrum.db`, such as `scrum.db.bak`, stays where it is and can be used
  as the backup.
- If the command in [Updating and going back](docs/updating.md#go-back-to-an-older-version)
  stops after moving part of the upgraded database, the page now says how to move those
  files back from the newest `upgraded-*` directory before running it again, so that the
  upgraded database stays in one directory and no records in its WAL file are left behind.
  A test lets each step fail in turn, in bash and in zsh, and follows the steps of the page.
- `item prompt` and `item rework` no longer send a message to another agent that has taken the
  name or pane of the item's agent. An agent counts as the same when it is in the item's pane or
  has the recorded agent session, so a renamed agent, one in another tab, and one whose session
  Herdr restored after a restart still get it. If nothing confirms it, `item prompt` sends
  nothing and says why, and `item rework` starts a new agent and says why.
- A card in a very narrow column, as in a window of 40 cells or at 80 with Cancelled and Archived
  shown, says whether it is marked. Where its marks have no room behind the key, the first of `✓`,
  `⛓` and `◎` goes into the free cell before it, as in `▸✓S-372`. The key stays whole and at its
  place. Until now it ended in `…`, which looked like a longer key that was cut.
- A due date is kept as `2027-01-31` however it was entered. `20270131` was accepted as well and kept
  like that, so its item only showed as overdue in the next year, and another machine got a date that
  the protocol does not have.
- Two columns no longer have the same title in a narrow window. Ready and Review could both be `Re…`,
  and Cancelled and Archived both `已…` in Chinese. Where the beginning of the status is not enough,
  the title has a short name, such as `Rdy (5)` and `Rev (4)`.
  [More](https://github.com/maybewaityou/herdr-scrum/blob/main/docs/board.md#what-a-narrow-column-shortens).
- Stopping the agent of an item follows the same identity rule. Finishing, cancelling or taking
  back an item, or starting it again over an earlier agent, closes the pane of the confirmed
  agent also after it was renamed and moved to another pane. Another agent that has taken its
  name or pane is left alone; when nothing confirms the agent, no pane is closed. Without an
  agent session on record, it still goes by the item's pane, or by the agent's name when the item
  has no pane.

## [0.5.0] - 2027-01-01

What is new since 0.4.0, in short:

- **Push after one question.** `herdr-scrum push`, or `>` on the board, shows which commits and items
  go where, asks once and pushes exactly those. The header says how many merged items are not pushed
  yet; nothing is ever pushed by itself.
- **Machines in the colours you like.** Give a machine a colour of its own, and set it together with
  the alias on the board: press `M`, select the machine and press `Ctrl-E`. `herdr-scrum hub machine
  NAME` does the same, and [the other
  computers](https://github.com/maybewaityou/herdr-scrum/blob/main/docs/machines.md#machine-colours)
  show both.
- **Plans with dependencies.** With `id` and `depends_on`, a sprint plan says which item waits for
  which. An unknown name or a cycle rejects the whole plan before anything is written.
- **Where the time goes.** `report flow`, or `Q` on the board, shows how long the items of a sprint
  took to develop, review and merge, compares your machines, and says how many merges an hour you get.
- **Two more reminders.** Where the Facilitator is on, it tells you once when an item has been In
  Progress or in Review for 48 hours, and once a day when fewer than three Ready items of the active
  sprint can start. `aging_after_hours` and `refine_below` in `[facilitator]` change this or turn it
  off.
- **More without a keyboard.** With a hub, `M Machines` in the last line opens the machines with one
  tap, and a push needs nothing but taps. In a low window, such as above the on-screen keyboard of a tablet,
  forms scroll and keep their buttons in sight.
- **Your own checkouts stay yours.** Accepting an item no longer deletes a directory in which you have
  checked out its branch, and no agent works in there. You get the command that brings the branch back
  into the item's worktree.
- **Settings are not guessed.** While `config.toml` cannot be read, what runs by itself waits instead
  of going on with the built-in defaults. And the Base Branch can be written as `origin/main`: what is
  merged there counts as merged, but herdr-scrum itself still merges only into a local branch.
- **When you update: the database changes.** The first command moves it from schema v73 to v80 and
  backs it up before. [Updating and going
  back](https://github.com/maybewaityou/herdr-scrum/blob/main/docs/updating.md) says how to return to
  0.4.0 with that backup.
- **When you update: close what is open, on every computer.** Quit every board and stop every
  `sync --watch` before the update, and start them again after it. Update all computers that share a
  board: 0.4.0 cannot open the copies that 0.5.0 makes, nor read a `config.toml` with a `color`.
- **When you update: some things behave differently.** Commands refuse what they used to take without a
  word: a field of `item edit` together with its `--clear-*` flag, an interval of `sync --watch` below
  1s, `report aging --hours 0`, a negative or future `standup --since`, and a second sprint with the
  same name. `item list --overdue` leaves out finished items, and `--not-ready` lists only Backlog and
  Ready ones. An item that was waiting to be merged may have to be accepted once more.

### Added

- `report flow [--sprint NAME] [--format md|json] [--out FILE]` breaks a sprint's Done items
  into development, review and rework, merge and queue, and total, and lists the rework count,
  machine (shown by alias; JSON keeps the real name in `machine` and the alias in
  `machine_alias`, taken from the copy on a joined board as the board does) and points. It
  summarizes the median, average and longest of each stage, compares machines with their
  completed item count and each stage's median, average and longest, and measures merge
  capacity when another item waits in the Merge Queue: average gap, merges per hour and
  average items In Progress meanwhile, weighted by their actual overlap in seconds. Only
  completed Finalizer rounds that merged a branch count as merges; cancelled merges or
  branchless cleanup have no merge stage. A stage an item did not go through is `-` and stays
  out of the averages; cancelled items are not listed. The board's `Q` opens the same summary
  in a scrollable chart window in the style and place of the burndown and cumulative flow
  windows; `↑`/`↓`, the wheel or touch scroll it when it does not fit. Waits for approval in
  Review count as review, as in the stage times.
- `herdr-scrum push` pushes what is merged into the Base Branch. It asks the remote where its branch
  is, lists the commits, the items and where they go, asks once, and pushes exactly the commit that
  it has shown; what is merged meanwhile stays for the next time. Where Git sets a `pushurl`, it asks
  the first push address instead of the address it fetches from, so the commits listed and pushed
  are those that the push target lacks; with several push addresses the first is the one compared
  with, and the output says so. `--dry-run` only shows it, `--yes` does not ask, and `--json` is for
  scripts. It never forces a push and merges nothing: if the remote has other commits, or Git has no
  remote for the branch, it says what to do; the merge command it gives keeps the user name of an
  `ssh` push address (`git@host:path`, `ssh://git@host/path`), so it runs as shown. Git asks for no
  password, each step has a limit, and a password or the user name of an address such as `https` is
  never shown. The advice about a missing password follows only when Git could not log in: when your
  `pre-push` hook or the remote refuses the push, or when that cannot be told, only what Git says is
  shown. To tell the two apart, Git is asked again in English (`LC_ALL=C`) with `--dry-run
  --no-verify`, so no hook runs then and the hook of the push keeps the environment that you gave
  it. The history of each item says who pushed it, when and up to which commit. Neither the board
  nor an agent pushes by itself, and [ADR 0007](docs/adr/0007-a-human-confirms-every-push.md) says
  why.
- The board says in the border of the header how much is merged and not pushed yet, such as
  `3 items not pushed (>)`, without asking the remote. The number counts against the same address
  that `herdr-scrum push` asks: the first push address when the remote has a `pushurl` of its own.
  When pushes go to another address than fetches, what a question or a push learns of that address
  is kept below `refs/scrum/pushed/`, and a `git fetch` from the fetch address does not change it;
  until then the number is hidden instead of being counted from the fetch address. `>`, or one
  click or tap there, shows where it goes, how many commits and which items, and asks; **Cancel** is
  chosen, and nothing is pushed before you have confirmed it. The push runs in the background and is
  done to its end even if you close the board. The line above the columns says what has come of it,
  and after a failure `>` shows the whole reason, with all that Git and your `pre-push` hook have
  written, however long that is. All of it works with taps alone and in a narrow window: what does
  not fit has buttons that turn its pages, and a long reason also has a scroll bar. The board of
  another machine does not show it. The key is `push` under `[keys]`; if you have bound another
  action to `>`, that one keeps it.
- Facilitator: `[facilitator] aging_after_hours` (default 48, `0` turns it off, and a board can
  override it) reminds the human once per visit when an item has stayed In Progress or in Review
  for too long, with the same time in status as `report aging`. It stays quiet while a review,
  checks or merge is underway or queued for the item, names the item, its status, how long it
  has lasted and the machine (by alias in notifications), and changes neither status nor order.
- Facilitator: `[facilitator] refine_below` (default 3, `0` turns it off, and a board can
  override it) reminds the human once a day when fewer Ready items can start than that while
  the Backlog has items. With an active sprint it counts what `item list --ready` shows and
  leaves out items in the start queue, names how many Ready items can start and how many items
  are in the Backlog, and lists the three highest-priority Backlog items with their key and
  title. When a Definition of Ready is configured, it also tells how many Backlog items do not
  meet it and what each of those three misses. It only goes to boards with activity in the last
  7 days, never to an archived one, and changes no item.
- A sprint plan can write what its items depend on. An item may have a short `id` that only
  the plan knows, and `depends_on` lists what it waits for: ids in the plan or keys of items
  already on the board, such as `["csv", "S-20"]`. An item reused with `existing_key` keeps
  its dependencies and can be named by its key. A repeated `id`, an unknown name, a
  self-dependency or a cycle rejects the whole plan and names the item, and nothing is
  written; dependencies are written with the items in the same transaction and checked like
  `item depend`. The text and JSON dry run, the applied `--json` and the board's plan preview
  show them, and the sprint planner prompt knows the fields. A plan without them behaves and
  prints as before.
- You can choose the colour of a machine on the board with `color` in `[machines.NAME]`, such as
  `color = "violet"`: one of the 16 names `cyan`, `sky`, `blue`, `violet`, `lavender`, `pink`,
  `teal`, `mint`, `indigo`, `purple`, `magenta`, `rose`, `coral`, `orange`, `brown` and `silver`,
  which suit every theme, or `#rrggbb`, which the dark and the light theme show as it is and `mono`
  ignores. A wrong one is refused with the name of the machine and what it can be. Machines without
  a `color` keep the one they had, also when others get one. It counts on cards, in the details, in
  the list of `M` and in the preview of a sprint plan, from the next refresh of an open board on.
  The template for a new `config.toml`, which `,` opens when there is none yet, lists all names in a
  section for machines.
- The colours need to be set only on the main machine, like the aliases: its copies of a board have
  them, and a joined board goes by these and not by its own `config.toml`. The database moves to
  schema v74, so update the plugin on all machines: an older version cannot open the new copies.
  Set a `color` only after the update, because an older version cannot read a configuration with it.
- You can set the alias and the colour of a machine without editing `config.toml`. On the board, press
  `M`, select the machine and press `Ctrl-E`: the form shows each colour in its look, and the board
  the result as soon as you save. `herdr-scrum hub machine NAME` does the same with `--alias`,
  `--color`, `--clear-alias` and `--clear-color`, shows what is set without them, and has `--json`.
  Only these two settings change: comments, order and everything else in the file stay as they are,
  and a link to a file elsewhere stays one. What is wrong, or already was, is refused with the
  reason; a wrong alias or colour names the machine too. On a joined board both point to its main
  machine.
- The list of `M` can be used without a keyboard: with a hub, or once an item is assigned to a
  machine, the last line of the board has `M Machines`, which opens it with one tap, and there are
  buttons below the list.

### Fixed

- When an item's Base Branch was a remote-tracking branch or a tag such as `origin/main`, an
  item whose branch was already merged there was still treated as unmerged: accepting it was
  refused, and items that depended on it kept waiting in the Start Queue. The checks looked for
  `refs/heads/<base>` instead of letting Git resolve the name. They now resolve the Base Branch
  as Git does, and a name Git cannot resolve counts as not merged. Starting an item also accepts
  a Base Branch that Git resolves as a remote-tracking branch or a tag.
- When the work of an item still had to be merged and its Base Branch was a remote-tracking
  branch or a tag, accepting it started a Finalizer that failed at the merge or changed a local
  ref of that name. Accepting and merging now refuse and say to set `[worktree] base_branch` to
  the local branch to merge into; the remote-tracking branch or tag is never changed.
- When two board windows had the push window (`>`) open while a push was under way and failed,
  closing the reason in one of them could leave the other showing `Pushing…` for good. The other
  window now shows the same failure and reason; closing a failure still forgets only the push that
  the window was showing.
- When the push window (`>`) is open while a push ends, it no longer closes: it shows how many
  commits were pushed and where, and whether anything merged meanwhile is not pushed yet (or that
  the remote has all that is merged). On failure it shows the same reason that `>` opens from
  `push failed`. It closes with `Esc` or `Enter`, or with **Close** by click or tap.
- Every form of the board now shows why it was not submitted inside the form itself, in the
  error colour right above its buttons, also in a window of only a few rows where the status
  line is covered. A field that has to change takes the keys and comes into sight, a long
  reason wraps and scrolls with the wheel, touch or PgUp/PgDn, and the reason goes once the
  content changes or the form is submitted again; the status line still says it as before.
  The Done confirmation keeps why an item cannot be accepted at the top of its dialog, in
  the error colour.
- After Herdr has started again, the board no longer takes somebody else's workspace or agent for
  that of an item. Herdr gives the ids of closed workspaces to new ones then, so the reason for a
  Rework could go to another agent, an item could follow the state of that agent or refuse to start
  because of it, and `item focus`, a start or a review could jump to another workspace, rename it or
  open tabs in there. Now the board first makes sure that each workspace on record is still the
  same. If it cannot tell, the workspace counts as closed and the item gets a new agent, see
  [When Herdr starts again](docs/working-with-agents.md#when-herdr-starts-again). Workspaces and
  agents that Herdr has restored, that you have renamed, or that were at work before this update go
  on as before.
- The sprint planner preview, `plan --dry-run` in text and `--json`, and the applied result now
  agree on the points of reused items: the preview shows the points the item has on the board and
  counts them in the total instead of the plan's points, and warns when the plan wrote different
  points that will not take effect. The `--json` preview marks them as `ignored_points`.
- `plan --dry-run` now refuses a plan that reuses an item that is missing, Done or Cancelled, as
  applying and the board's planner preview do, instead of printing a preview that fails when it
  is applied.
- When `config.toml` cannot be read, the background timer, the live connection, a sync, the board
  and the agent event hook now pause what depends on the settings instead of using the built-in
  defaults or the previous ones: dispatching from the Start Queue and choosing a machine, starting
  queued items on this computer, reporting the Base Branch, Automatic Review, the Merge Queue,
  timebox auto-close, the Facilitator and notifications. Messages still go out and arrive,
  Completion Reports that have arrived are still taken in, and the computer stays online; the next
  sync goes on once the file is corrected. The existing config error notices of the board,
  `hub status` and `watch status` say that dispatch is paused.
- When `config.toml` cannot be read by the time a tab runs a command that the board had already
  opened, that command no longer starts, merges, reviews, checks or prepares ahead with the
  built-in defaults: `item start-queued`, `hub rework`, `item finalize continue`,
  `item finalize prepare`, `item review continue` and `item check --round` say why, give back
  their place, and leave the step to the next sync once the file is corrected. Commands that you
  run yourself in a terminal still warn and use the built-in defaults.
- The tab of `item finalize prepare` that paused because `config.toml` could not be read stayed
  open after the file was corrected and the next sync prepared the item ahead again. The next sync
  now closes it, as it does for the other commands that run in a tab.
- The Facilitator's Sprint Review and Retrospective reminders write the sprint
  name as it is in their text and quote it in the commands they show only when
  the shell needs it: `--sprint S1` for an ordinary name, while a name with
  spaces or quotes still reaches the command as one word.
- The Facilitator's reminder that no sprint is active names the key that `[keys]`
  binds to `planner` instead of always `G`, and gives only `herdr-scrum sprint
  start` when `planner` has no key.
- Automatic Review no longer stops with `starting a Reviewer was interrupted` if the process that
  starts the Reviewer is killed after the review has begun. The next sync goes on with that
  Reviewer, or with its verdict, and does not ask for a second one.
- With Automatic Review on, a report that comes while the item is being merged no longer starts a
  review beside the finalizer, whose checkout the checks then ran in. The review follows once
  the finalizer has ended its turn. A report without new commits leaves the merge alone.
- `item finalize finish` only merges what was accepted, whether a human or the board has accepted the
  item, with Automatic Review on or off, and whether or not the agent has reported what is new. If
  there are newer commits, the item stays in Review, and the reason names them. The human accepts the
  item again, or with Automatic Review on they are reviewed once the agent has reported them. The
  merges that the finalizer makes do not count. A queued item with new commits no longer gets a
  finalizer, and is not prepared ahead. What counts is the commit at the moment of the acceptance, not
  the one after its checks. If new commits come while `finish` runs, the item stays in Review for them
  instead of going to Done. Items that were queued to be merged before the update may have to be
  accepted once more. The database moves to schema v78.
- After `item finalize cancel`, a report no longer starts an Automatic Review beside the finalizer that
  is still at work. The review begins once that one has ended its turn or is gone.
- Automatic Review no longer misses an item if the process that reports it, or moves it to Review, is
  killed right after that. The next sync begins with the review. The database moves to schema v80.
- A verdict that comes after Automatic Review has stopped for the lack of one now also counts if the
  process that records it is killed right after that: the next sync goes on with it, and the item no
  longer waits for the human.
- Turning the wheel between two clicks makes the second one a new click even where the wheel
  scrolled nothing, such as at the end of a list or over an empty column, so it no longer acts
  as a double click that expands a column or moves an item.
- A second tap right after a button that acts at once, the push label of the header or the
  chosen button of the push question, does nothing more instead of scrolling the reason,
  closing the next question or selecting what is behind it.
- The form for a machine's alias and colour keeps showing why a value was not saved in a low
  window instead of dropping the reason when there are only a few rows.
- `item edit` now refuses a field together with its `--clear-*` flag, such as `--points 5
  --clear-points`, instead of clearing the field and silently ignoring the value; the other fields
  already did.
- `sync --watch --interval` now refuses an interval shorter than 1s instead of silently using 1s,
  and its help and error examples no longer suggest 500ms.
- `sprint review --print --json` always has `tag`, `null` when the sprint has no tag, instead of
  leaving the field out.
- `report flow` and the Flow window now keep a row for each machine even when one machine's alias
  is the name of another machine, instead of joining the two into one row.
- The Flow window wraps lines that are wider than its frame, so in a narrow window the longest
  column and the machine headings are not cut off and can be reached by scrolling.
- `hub machine` names the machine when it refuses an alias or a colour, as the settings do.
- When two board windows have the push question open and one of them pushes, confirming the other
  one's old question no longer starts another push or writes a second history event; it closes the
  question and shows what has arrived.
- Archived boards no longer get the Facilitator's reminders or desktop notifications from a
  background sync. Editing a sprint so that it ends on another day announces the new end again,
  and the Sprint Review and Retrospective reminders quote a sprint name that has spaces or other
  shell characters in the commands they show.
- The sprint planner no longer offers Done or Cancelled unsprinted items for reuse, and a plan
  that reuses an item that is missing, Done or Cancelled is refused when it arrives instead of
  when it is accepted. A message typed but not sent when a plan is accepted is kept as a draft,
  and reopening the planner no longer replaces a newer message with an older draft.
- The Codex planner remembers its thread after a turn that timed out or failed, so the next turn
  goes on with the same conversation instead of starting a new one.
- When an agent is Waiting for Approval, the details, the history and the status line name the
  keys bound in `[keys]` for `focus` and `start`, `rework`, `review` or `done`, and name an
  action without a key as `no key`; notes stored before still show the keys of today. The
  command line, tab transcripts and notifications have no keys and name the commands, such as
  `item focus S-1` and `item review start S-1`, instead of the default keys.
- When Herdr had been told to create worktrees in another directory and the worktree of an
  item whose path the board had recorded was removed, `item check` and accepting gave `herdr
  worktree create`, which created it at the new directory, and the next refusal only then moved
  it back. The command now creates the worktree again where the board recorded it, quoted so
  that a path with spaces, quotes and Chinese can be run as it is.
- Agent briefs of tasks, reviews, reworks and finalizes, and the advice after a rewritten
  history, quote a branch or reference name that the shell would split or expand, such as one
  with a quote, `$` or `;`; ordinary names stay as they are. The English and Chinese briefs
  both do this.
- In a low window, such as a tablet with the on-screen keyboard, the forms scroll their fields:
  the field with the keys is always in sight, the wheel, a touch scroll and the keys scroll the
  others, and the buttons stay visible at the bottom. The sprint planner keeps the line being
  typed and the frame of its input, giving the room to the conversation above it. The Details
  panel takes no rows when there is not even room for one line of its text, and the status line
  says that Enter opens the details in the full popup. High windows look as before.
- A Reviewer of an item whose worktree Herdr created without naming its path now gets the
  worktree and its commit in the brief, instead of the main checkout. The same path is named by
  `item start --dry-run` and `item review start --dry-run` when the item already has a worktree.
- If an item is moved out of Ready or Review while its agent is still starting, the agent no
  longer receives its brief; the launch is checked again before the brief is sent.
- A handed-over item that waits for the last work of another machine keeps its first place in
  the Start Queue while that work is on its way, also when an item is queued after it: that item
  waits for room instead of starting in its place, here or at the machine that the queue chose
  for the handed-over item. The wait and the kept place end with the time limit for the last
  work, as before, and the queue counts the item in the number of items ahead.
- A Reviewer stays with the worktree of an item whose branch is there, also after the board's
  `workspace_mode` was changed from `worktree` to `shared`.
- When `workspace_mode` was changed from `worktree` to `shared` or `per-item` after the item's
  worktree had been removed, a Reviewer or the new agent of a Rework started in the main
  checkout even though the item's branch still had commits that the Base Branch lacks. They now
  work on the branch again and create the worktree again if it is gone; once the branch has no
  commits or its commits are merged, they follow the new mode. Your own checkouts are left as
  they are.
- When `workspace_mode` was changed from `worktree` to `shared` or `per-item` after the item's
  worktree was gone, `item check`, accepting and Automatic Review ran the Definition of Done
  checks in the main checkout even though the item's branch still had commits that the Base
  Branch lacks. They now check the branch again and create the worktree again if it is gone;
  once the branch has no commits or its commits are merged, the new mode counts.
- After `workspace_mode` was changed from `worktree` to `shared` or `per-item`, the changes,
  progress and badges that the board showed for an item followed the new mode while its branch
  still had commits that the Base Branch lacks, unlike its checks. They now use the same branch
  as the checks, and a refresh asks Git for no more processes per item than before.
- When the Base Branch was a remote-tracking branch or a tag such as `origin/main`, the check
  whether an item's branch had unmerged commits looked for `refs/heads/<base>` and took the
  failure for not merged. The branch stayed treated as worktree even after it was merged. Git
  now resolves the Base Branch by whatever name it has; if Git cannot resolve it, the branch
  counts as not merged and nothing is deleted.
- After `workspace_mode` was changed from `worktree` to `shared` or `per-item` while the item's
  branch still had commits that the Base Branch lacks, unlinking the item, archiving it and
  carrying it over when a sprint closes or a timebox ends released it by the new mode: the
  managed tab was closed and the workspace badges were not cleared. They now release the item
  in the mode of its work, as the checks do, and leave its commit and worktree where they are.
- When Herdr had been told to create worktrees in another directory, a Reviewer or the new agent
  of a Rework that reopened a removed worktree created it where Herdr creates worktrees now
  instead of where the board recorded it. They now create it again at the recorded path, as the
  refusal command of `item check` and accepting does, and open that checkout in Herdr.
- The Start Queue of a joined machine now shows an item whose machine was sent away as waiting
  until that machine is back, and an item handed over from it as waiting for the last work from it,
  as the main machine does. Copies of a board left out which machines were away and which
  had been handed over, so joined machines showed these items as ready to start once another
  machine had room.
- The board's "not pushed" count now also appears after a question when the push address has no
  branch yet: every commit merged into the Base Branch counts as unpushed, and a push records where
  the branch is as usual. What is kept of a push address changes with the user name of an `ssh`
  address, so changing only that user name hides the old count until the new address is asked, and
  no password is saved.
- Confirming the return of marked items to the backlog now looks at the items again: items
  that became Done or Cancelled, were archived, or left the sprint while the question was open
  are skipped and named in the message, and the rest return to the backlog; the direction never
  turns into joining the sprint.
- Quitting the board with a built-in form open keeps a draft that was restored and left
  unchanged, including the prompt and Rework forms; changing it back to the values the form has
  without a draft removes the old draft. Drafts of other forms stay.
- If writing the checkout of a Base Branch fails because the disk is full even though the estimate
  found room, for example because APFS reports about 2% more free room than it gives, `hub follow`
  notes how much is needed with a margin in `scrum-follow-room` and no longer writes the files
  again every minute until there is that much. Once there is room it goes on by itself. Failures
  for other reasons are retried as before.
- A review that ends while the sync is handling its Reviewer's exit is no longer written down
  as a Reviewer that exited without a verdict, and the human is not told so after the review
  was approved.
- Accepting an item no longer takes Definition of Done checks as passed when the checkout got
  another commit while they ran. With `enforce = "block"` the item stays in Review; with
  `warn` it moves on with a warning that says to run the checks again.
- `retro write` and `sprint review` now write the document as a whole through a temporary file,
  and the document and the items it creates on the board (action items and feedback) change
  together or not at all: if the file cannot be written, the board is left as it was and an
  existing document stays byte for byte; if the board cannot be written, no new document is
  left and an existing one stays byte for byte. Writing them again after a failure does not
  create duplicate action items or feedback. The board's Retrospective and Sprint Review use
  the same path.
- `plan --dry-run` now checks `--name` as applying does: a blank name or one already used
  by another sprint is refused instead of printing a preview. A dry run shows the trimmed
  name that applying would write.
- `retro add-action --accept` now takes acceptance criteria that start with `-` (a Markdown
  list), as `item new --accept` and `item edit --accept` do, instead of refusing the value
  as an unknown option.
- CLI help and the documentation now match the commands: native agent arguments are the
  value of `--agent-arg` and may start with `-`, `item list --text` also matches labels,
  `item list --ready` counts archived blockers as no longer open and excludes only
  assignment to another machine, and adding an existing dependency does nothing.
- `sprint edit` on a cancelled sprint now says that it is cancelled and cannot be edited,
  instead of calling it closed.
- `standup --since` now refuses negative durations such as `-5h` and timestamps in the
  future, and names the accepted forms (`24h`, `7d`, `90m` or RFC3339) instead of setting
  the window start in the future or leaving the report empty without a word.
- `report aging --hours` now accepts only a whole number of at least 1 and refuses other
  values with a message; `0` and negative numbers no longer show a threshold that differs
  from the one the report uses.
- `boards goal set` with a blank text now says the Product Goal must not be empty, instead
  of speaking of an item title.
- `export --format md` now includes cancelled items in a `## Cancelled` section at the end,
  when there are any, as JSON, CSV and HTML already had them.
- `retro write` no longer shows the done points of a cancelled sprint as its velocity: a
  cancelled sprint records no velocity, so its Retrospective leaves the Velocity line out, as
  `report velocity` leaves the sprint out.
- The form for starting one item no longer disappears in a window of 40 columns or narrower:
  it keeps the room for its fields, the agent and the button. The form for linking an item is
  also wide enough for its values there, instead of shrinking to a column of labels.
- The preview of a description or acceptance text in the new-item form is cut by display
  columns, so Chinese and emoji end in `…` like English text instead of being cut off by the
  form without an ellipsis.
- The header hint that closes an overdue sprint and the line on a card that says how to answer
  an agent waiting for the human use the keys bound in `[keys]` instead of `X`, `f` and the
  other default keys, and leave the hint out when the action has no key.
- The Chinese message for an item that no machine takes says that no machine accepts it,
  instead of saying that there is no machine to choose.
- `item edit` with other fields and `--parent` or `--clear-parent` now writes either all of
  them or none. A refused parent, such as the item itself or one that would close a cycle,
  no longer leaves the other changes applied.
- The heading of the `standup` document now names the local date of the report, as the
  file the board writes already did, instead of the UTC date. In the evening west of UTC,
  for example at UTC-5, it no longer shows the next day.
- `standup --since` with a malformed value such as `1天` or `中` now reports the usual
  `invalid --since` error instead of panicking.
- `item list --not-ready` now lists only Backlog and Ready items that miss a Definition of
  Ready rule, as the board and documentation say, instead of every unfinished or finished
  item that has no acceptance criteria or points.
- `item list --overdue` no longer lists Done or Cancelled items, as the documentation says
  and as the board already behaved.
- `sprint start` and a new sprint from `plan` now refuse an empty or already used sprint
  name, as `sprint schedule` and `sprint edit` already did. Starting a second sprint with
  the same name after closing one, or with the default name on the same day, no longer
  creates two sprints that `--sprint NAME`, the review and retro documents and feedback
  could not tell apart.
- `Ctrl-Z` no longer changes the status of an item that another process archived since its
  move; it says to restore the item first.
- Feedback in the Sprint Review that cannot be saved stays in the input with the reason, so
  it can be sent again instead of being lost.
- The `m` move picker now follows the item as it is when the move is chosen: if another
  process blocked it meanwhile, moving it back to In Progress asks for the unblock note; an
  item archived meanwhile is refused; and undo returns to the state it had when it was moved.
- Confirming the archive of marked items no longer restores an item that another process
  archived while the question was open: the item stays archived. Marked items that were
  archived already are still restored as before.
- With marked items, `m` and `s` now act on the marked items whatever card is selected, also
  when the selected card is archived.
- Switching the sprint view with `V` now drops the marks of items that are not in the new view,
  as a reload does, and reads again what the cards show besides their items. Batch actions no
  longer act on cards of the previous view.
- When Codex's quota cannot be looked up, the last shortage that a review recorded on any board
  decides who reviews: while the renewal it names has not passed, the fallback reviews instead of
  Codex, also when a Reviewer of an automatic review stops without a verdict and the quota cannot
  be looked up again. The recorded reason and renewal time appear as before, and `doctor` names
  the same next Reviewer. Once that time has passed, or if no shortage was ever recorded, Codex
  reviews as before; when the quota can be looked up, nothing changes.
- The event hook for agent status changes no longer waits while the checks or tests of an item
  run. It ends at once and holds none of Herdr's 32 plugin command slots, so other events are not
  dropped because the limit is reached. The process that ends the checks or test has the board
  sync when the agent counts as stopped, also without an event, a background timer or a live
  connection. When an agent counts as stopped is unchanged.
- A machine name in the title of an item or in other text of a notification is no longer replaced
  by the machine's alias. The alias appears only where the notification names a machine.
- On a joined board, messages in the status line show the machines with the aliases from the copy,
  as the rest of the board does, and not with those of this computer.
- When `config.toml` on the main machine cannot be read for a moment, the background timer and the
  live connection keep the aliases and colours that the copies already have and send no new copy
  because of it. Once the file is readable again, a change arrives with the next copy.
- A command that does a Hub step while `config.toml` cannot be read, for example a dispatch
  without the live connection, still warns and goes on, but no longer replaces the aliases and
  colours in the copies with the built-in defaults. Once the file is readable again, a change
  arrives with the next copy.
- Accepting an item no longer deletes a checkout of your own. If the item's worktree was gone or on a
  detached HEAD and you had its branch checked out in another directory, that directory was merged
  from and then removed, with the files in it that Git ignores. Now the item stays in Review, and the
  refusal has the command that gets the branch back into the item's worktree and leaves your files
  alone. The same goes for the main checkout, in which the Finalizer used to work if it was on the
  item's branch, and for the clean-up of an item on another machine. The database records for this
  which worktree the board has created (schema v77).
- Accepting an old item, whose worktree is not on record, no longer deletes a checkout of your own
  that happens to have the same directory name. The board takes a worktree for its own only if it
  has started the item and the worktree is exactly where Herdr creates it, so items that an older
  version has started are merged and cleaned up as before. If there is no record that the board has
  started an item, its branch is not merged and nothing is removed: the refusal has the command with
  which you merge it yourself.
- No agent works in a checkout of your own any more. If the item's worktree was gone and you had its
  branch checked out in another directory, a restart, a Rework with a new agent, a Reviewer and the
  checks went on in there. Now they are refused, with the command that gets the branch back into the
  item's worktree and leaves your files alone. Work that arrives from another machine waits in the
  same way.
- An item whose branch is not merged is no longer Done because the main checkout is on that branch.
  If no Base Branch was recorded or configured, the branch counted as its own Base Branch, so that
  nothing seemed to be left to merge. Accepting it is refused now until the main checkout is on
  another branch or `base_branch` is set.
- An item that was started on a branch is no longer Done without a check while the directory of its
  repository is not there, for example because a disk is not mounted. It stays in Review, and the
  refusal names the directory. `item move ... done --force` still skips both.
- A temporary file that a killed `backup --out` left beside its target is deleted by the next
  write to the same target once it is ten minutes old; other files and newer temporary files
  stay.
- A temporary file that a killed save of a requirements document left under `docs/requirements`
  is deleted by the next save of any requirements document once it is ten minutes old; files of
  the user and newer temporary files stay.
- Accepting a plan whose requirements document cannot be saved removes the empty
  `docs/requirements` and `docs` directories that it had just made; directories that were there
  before stay.
- A backup keeps the commit that a Rework returned, so a restored board still knows that
  Automatic Review does not judge that commit a second time. Older backups without it restore as
  usual.
- `boards leave` no longer says that the hub did not answer in time when stopping the agents took
  longer than one request to the hub. After that the hub gets its own time again, and the board
  is left once it answers.
- `boards join` no longer says that the hub did not answer in time when recording the board here
  took longer than one request to the hub. After that the hub gets its own time again, and the
  board is joined once it answers. `hub invite`, `hub revoke` and the other places that ask the
  hub after local work do the same.
- A pane of another Herdr session with the id of the agent of a dispatched item counted as that
  agent there: `item check`, `item block`, `item unblock`, `item steps` and `item move KEY review`
  changed the item, although every session numbers its panes from `w1:p1`. The pane now counts only
  if the link of the item is in the same Herdr session; the worktree still counts in every session.
- If an interrupted start could not close an earlier agent because its Herdr session never
  answered, the steps retried forever and the main machine went on showing the item as starting.
  They retry for ten minutes, so that a slow computer can answer, and then tell the main machine
  why the item did not start, with `not_started`. The earlier agent is left as it is if it is not
  certain to have stopped, and its pane has to be closed there. The database moves to schema v76;
  an older version cannot open the new copies and says so.
- A new start that could not close an earlier agent because its Herdr session was busy or did not
  answer failed at once with `not_started`, although the computer may have been busy for only a
  moment. It now waits for the same ten minutes as an interrupted start, with the same steps, and
  an error that waiting will not mend is still reported at once. No other agent starts while the
  earlier one cannot be stopped.
- After the hub refuses this computer for good, an update of herdr-scrum makes the background
  timer and the live connection try once more. If it works, they go on; if the hub still refuses,
  they stay stopped until the next update. A revoked connection still needs a new connection code.
  The database moves to schema v75; an older version cannot open the new copies and says so.
- When the hub refuses only the event stream for good while the rest still answers, the live
  connection goes on with the other requests and tries the stream again after a minute, then with
  pauses that double up to an hour. Once the stream answers again, it connects by itself.
- With several boards, the acceptances that the Check Queue shows on the copies of a shared
  board are only those of that board. A waiting acceptance of another board no longer keeps a
  row in `shown_acceptance` or makes a copy change, and rows that an earlier version wrote for a
  board that is not shared any more are cleared.
- `doctor` no longer says `no DoD checks to run before the Reviewer` based only on the global
  `[dod]`. It looks at the boards here that have Automatic Review on, names the ones with no
  checks, and leaves out archived boards and boards joined from another machine.
- A requirements document is written only when it is whole: the text goes into a temporary file
  beside it, which is renamed to the document's name. A failed write, such as on a full disk,
  leaves no partial file behind, and a retry uses the name that it would have had.
- When `hub status` finds the hub answering, the live connection tries a refused event stream
  again at once instead of waiting for its next pause of up to an hour.
- If the disk has too little room for the new files of a Base Branch, `hub follow` does not write
  them to `.git/objects` again every minute only to find that out. It notes how much is needed in
  `scrum-follow-room` in the Git directory, and tries again once there is that much, when the main
  machine has new commits, or after an hour. The reason now says how much has to be free in all.
- Files that you delete or empty after `hub follow` was interrupted stay like that in three more
  cases: if an attempt that was interrupted as well had already put them back, if the disk keeps
  only whole seconds or no date at all (HFS+, FAT and exFAT), and if the file is empty in the new
  commit too.
- When Git fails to move the Base Branch and is then stuck a second time, the old files are back
  after 2 seconds, as documented. Until now they could wait for Git to end, for more than a minute.
- On a board with only one column, the footer no longer shows the `z` hint to expand a column,
  which does nothing there.
- The line above the columns counts its separators by display width, so the hidden columns and
  their counts fit whole one column longer before they are shortened.
- The Chinese board says `恢复全部列` for restoring columns, `清除过滤` for clearing the filter and
  `收尾 Agent` for the Finalizer in every message and in the Chinese Finalizer brief. The help now
  says which layers the quit key leaves, and the start queue hint says that the machine it chooses
  takes new items and can accept the item. Other messages use `这台电脑` for this computer, `评审`
  for Review, `等待你确认` for Waiting for Approval, `报告了完工` for reporting completion,
  `匹配过滤条件` for matching the filter, `跳过，直接整理回顾` for skipping to the Retrospective, and
  `解除阻塞`/`解除关联` in the key help.
- `doctor` now reports `[dod] enforce = "block"` without any item that has a check also when
  `[dod]` has no items, instead of saying that the Definition of Done is not configured.
- `doctor` no longer names archived boards or boards joined from another machine as lacking
  DoD checks when a `[boards.<slug>.review]` section turns Automatic Review on for them.
- `doctor` shows the Facilitator settings of a board that enables it through
  `[boards.<slug>.facilitator]`, instead of the global defaults around it.
- `doctor` no longer warns that the hub knows no machine with a name in `[machines]` when the
  hub did not answer this time: the list from an earlier answer says nothing about now.
- A value under `[keys]` that is not a string, such as `help = 1`, now only means that this entry
  has no effect and gets a warning, as the other entries under `[keys]` do; the rest of the file
  counts, and other type mistakes still make the whole file invalid.
- `doctor` now shows how `[boards.<slug>.facilitator]` overrides change the Facilitator settings,
  naming each board whose settings differ from the global ones and where; without overrides the
  summary is as short as before.
- `hub status` and `hub connect` now warn when `config.toml` cannot be read and use the
  built-in defaults, as the other commands do.
- `hub machine` no longer reports that the machine is unknown after clearing the last alias
  or colour of a machine that was written with dotted keys or an inline table.
- `hub machine NAME` on a computer that shows another machine's board now reads the alias, the
  colour and the main machine from the copy even when `config.toml` here has a mistake, as it
  already did when changing them.
- The sprint planner detects skills that a Claude plugin declares in `.claude-plugin/plugin.json`
  as one path string, or as a directory that contains the skills.

## [0.4.0] - 2027-01-01

What is new since 0.3.0, in short:

- **Several computers, one board.** Connect your computers through a hub that you run yourself,
  share a board and start items on any of them. Finished work comes back to the main machine to be
  reviewed and merged; see [Several
  machines](https://github.com/maybewaityou/herdr-scrum/blob/main/docs/machines.md).
- **Items that start by themselves.** `item start --queue` starts each of the items you name once
  everything it depends on is Done and there is room, and can choose the computer as well.
- **Automatic Review.** With `[review] auto = true`, what an agent reports is checked and reviewed,
  and goes back to it with the reason if it is rejected. With `auto_done = true` as well, approved
  work is accepted and merged without you; both are off by default.
- **Review with less effort.** `D` shows what an item changes, `w` returns it to its agent with your
  reason, and the Reviewer gives a verdict on every acceptance criterion.
- **Safer merges.** The Base Branch only gets work that has passed its tests together with it, and a
  board merges one item at a time.
- **Agents say what they have done.** They report how many of their steps are finished, sum up their
  work at the end, and leave follow-ups that you can turn into new items.
- **Cards that you can read at a glance.** They show the kind of work, the agent, how far it is, for
  how long it has been at it and how many lines have changed. `z` or a double click expands a column.
- **You see what waits for you.** The header counts the items that need you, `y` goes to the next one,
  and `o` lists all your boards. Notifications only come when an item needs you, and only once.
- **It goes on while the board is closed.** The status of an agent arrives as soon as it changes, and
  `watch install` has every board synced, and the Facilitator run where it is on, once a minute.
- **Worktrees that are ready to use.** The files named in `.worktreeinclude` are copied and `[worktree]
  setup` runs before the agent starts. Each board can have its own settings for this, the review and
  the merge.
- **Sprint Review and Retrospective on the board.** When a sprint closes, the board asks whether to
  hold them. The planner can draft the Retrospective for you, and you choose which actions to keep.
- **The whole board in Chinese, and in light terminals.** `[ui] locale = "zh"` now covers all fixed
  text and the board's own messages, and the default theme follows the background of the terminal.
- **When you update: the database changes.** The first command moves it from schema v20 to v73 and
  backs it up before. [Updating and going
  back](https://github.com/maybewaityou/herdr-scrum/blob/main/docs/updating.md) says how to return to
  0.3.0 with that backup.
- **When you update: close what is open.** Quit every board and stop every `sync --watch` before the
  update, and start them again after it: they would go on with the old version, which may not work
  with the new database.
- **When you update: some things behave differently.** The board opens with all unfinished items
  instead of only the active sprint, and `q` goes back one step before it quits. `base_branch` now
  belongs to `[worktree]`, but its old place in `[finalize]` still works.

### Added

- A machine can have an alias for the board in `[machines.NAME]`, such as `alias = "M6 主机"`. It
  may have Chinese, uppercase letters and spaces, is trimmed and at most 20 display columns wide,
  and must be unique and not the name of another machine with a setting. The board shows it
  everywhere a machine is named to the human: on cards, in the header and status line, in
  swimlanes and charts, in the details and dialogs, in the list of `M`, and in desktop
  notifications. The details and the item detail popup write `M6 主机 (next-m6)`, the list of `M`
  writes the real name in the secondary colour after the alias, `hub status` writes
  `next-m6 (M6 主机)` and `hub status --json` has `alias` (`null` when there is none). Commands,
  `[machines.NAME]` and `[wip_limits.machines]`, `machine` in JSON, history, task briefs and
  messages between machines keep the real name and accept no alias. A machine keeps the colour of
  its name, the filter `/` finds both the alias and the real name, and a change counts at the next
  refresh of an open board.
- The aliases need to be set only on the main machine: its copies of a board have them, so the board
  looks the same on every computer, also in the header and in the list of boards. A change there
  arrives with the next copy, and an alias that stays the same does not cause one. A joined board
  goes by these aliases only, not by those in the `config.toml` of the computer that shows it. The
  database moves to schema v71, so update the plugin on all machines: an older version cannot open
  the new copies and says so.
- The history says what an edit of an item has changed: `changed: points, acceptance`, or `changed
  by an agent: acceptance` if it came from the pane of an agent that works for a board. If the
  description or the acceptance criteria have changed, it keeps the text from before, which
  `item show --json` has in `edit.before` of the event, next to `edit.by_human`. Until now it only
  said `fields updated`. Backups have this too, and edits from before the update stay as they are.
- If the acceptance criteria or the description of an item have changed since the work on it began,
  the review brief also has the earlier text and says who changed it and when. The Reviewer judges
  whether the change is justified. If an agent has made a requirement weaker without a reason that
  can be verified, the Reviewer goes by the earlier text. So with `review.auto_done`, an agent
  cannot lower its own bar without anybody noticing. What an agent has changed stays in the brief
  until the item is accepted, also when the item goes back to Ready and is started again; accepting
  it settles earlier changes once it is opened again. Who may edit or accept an item stays the
  same, and so does the brief of an item whose texts have not changed.
- `[extra_agent_args.<kind>]` in the configuration has more arguments for one kind of agent, by
  what the agent is for: `easy`, `medium` and `hard` for work on an item of this difficulty,
  `review` for Reviewers and `finalize` for Finalizers. So easy items can do with a lower reasoning
  effort or another model. They come after the ones of `[agent_args]`. Each item of a start gets
  its own, by the difficulty that it has when its agent starts, and `--agent-arg` replaces both
  tables. On another machine, the tables there and the difficulty of the item count. A list or a
  string written directly under `[extra_agent_args]`, such as `claude = ["--effort", "high"]`, is
  reported with its line and says to write a `[extra_agent_args.claude]` section with those keys.
  Without the new table, all agents get the same arguments as before.
- When the board ends an agent, the programs that it has left running in the background end with
  it, also those without a terminal: when an item is taken back, here or on another machine, when
  it is cancelled or Done, and when the tab of a Reviewer or Finalizer closes. Until now they could
  go on for hours. They are asked to end first and killed after five seconds, in the background, so
  nothing waits for that or fails because of it. Only what the agent has certainly started ends:
  your own programs in the same worktree, other agents and their checks go on. What may be yours or
  cannot be ended stays, and you are told what it is: in the history of the item, on the status line
  of the board and in a notification. The history also says what has ended. While an item is in
  Review, all that its agent has started keeps running, so that you can try it.
- Items returned for Rework have a red `↩` line on their card in In Progress and Blocked, below
  the machine and above the agent: `↩ returned · review`, `↩ returned · checks`,
  `↩ returned · merge` or `↩ returned · by you`, and from the second return on
  `↩ returned 2× · merge` (in Chinese `↩ 已退回 · 审核未通过`, `↩ 已退回 · 校验未通过`,
  `↩ 已退回 · 合并失败`, `↩ 已退回 · 你退回的`, `↩ 第 2 次退回 · 合并失败`). It stays while the
  item is worked on again, hides in Review, is red rather than yellow and does not start the
  light on the progress bar; a narrow column drops the reason first and shortens the words
  without cutting the count. An expanded column adds the first line of the reason. The details
  panel and the popup show the latest return before the description, with its kind, who
  returned it, the local time, which time it was and the whole reason with its line breaks,
  also in Review and until Done; `item show` prints the same, and `--json` has `rework` with
  `at`, `by`, `kind`, `reason` and `count`. Each return is recorded in the event's `payload_json`
  (`review` with the Reviewer agent's kind, `checks`, `merge` or `human`), without a schema
  version; older records without a kind say only that the item was returned, and boards of
  other machines show the same record from their copy.
- While somebody is at work on an item, a short light moves over the progress bar on its card, from
  left to right every two seconds: as far as the step that is being done, or over the whole bar if
  the steps are unknown. It goes by what the card says, so it moves while the agent is `working` and
  during the checks, the review and the merge. It does not move in a queue, while the item waits
  for you, when the agent has stopped or its machine is offline, or on the board of another machine
  that is not updated any more. Only the colours change, and the board is drawn ten times a second
  only while such a bar is on the screen. In GNU Screen, and in a terminal that does not say
  that it shows all colours, the bars have colours of its palette, so that the light can be seen
  there too.
  `[ui] animations = false` turns it off as well.
- When an item goes to another column, its card glides there on a flat curve in about half a
  second and is highlighted for a second, whoever has moved it: you, an agent, Automatic Review,
  another machine, or a new copy of a joined board. Keys, clicks and the selection go by the new
  places at once. At most three cards glide at the same time. `[ui] animations = false` turns it
  off without reopening the board. The board draws more often for it only while a card is on its
  way, and terminals that know synchronized output show each frame as a whole.
- With `[finalize] prepare_ahead = true`, the next item of the merge queue is prepared while one
  is still being merged: a second finalizer merges and tests it on top of that one. When the first
  item is merged and the Base Branch has nothing else that is new, the next one is merged right
  after it, without a build or a test. If the first one fails, is cancelled or returned, or the
  Base Branch gets other commits, what was prepared does not count, and the item is merged as
  before. It is prepared in a checkout of its own, so commits of one item never get onto the
  branch of another. A conflict or a failed test there only counts once the first item is merged.
  The card, the details and `item show` say `preparing ahead` or that it waits for the first item,
  and `--json` has `prepared_ahead`. It is off by default, a board can have its own value, and
  merges still go one at a time. The database moves to schema v65.
- Cards in Done show how long the item took in all, such as `5pt·P1·1h8m`: from its first
  time In Progress until it was completed, the same cycle time as `report cycle`, in two
  units (`45m`, `1h8m`, `2d3h`, `<1m` under a minute). It is fixed and shown on the board of
  another machine too. A narrow column first shortens it to one unit (`1h`) and then leaves
  it out before the points. Cancelled and archived items have none, nor does an item that
  was never In Progress. The details add a `cycle time` line with the total and the start
  and end times.
- A column of the board can be expanded with `z`, or by a double click anywhere in it, also on
  a card: the board then shows only it and its two neighbours, which keep the width of a
  column, while it takes the rest, and the line above the columns names the hidden columns with
  their item counts. In the expanded column a double click on a card opens the details of the
  card, while one on its title, frame or blank part restores all columns. While another column
  is expanded, a double click on a card expands that column instead without opening the
  details; while a filter is typed, only the double click that opens the details ends the
  input, keeping the filter. `h`/`l` and the arrow keys move to the next column and expand it,
  and so does a click anywhere in another column; the wheel never changes the widths. Two taps
  of a finger that are a few cells apart count as a double click there. `Esc` restores all
  columns after the marks and the filter, and `y`, the filter or an item that changes status
  expands the column of the card it selects. The expanded column belongs to the open board and
  is not saved; `[keys] toggle_expand = "..."` changes the key.
- The cards of an expanded column show more: the title is not cut and what a narrow column
  shortens or leaves out is written in full. Beyond the ordinary lines, at most three more
  show the beginning of the description, the labels and the items it waits for in Backlog,
  Ready, Cancelled and Archived; the step being done and how many acceptance criteria are met
  in In Progress; the reason in Blocked, in at most three lines; the beginning of the
  Completion Report and of the Reviewer's note in Review; and the Completion Report and the
  completion time in Done. Markdown marks are stripped, lines that do not fit end in `…`, and
  rows without content take no room.
- `hub status` on the main machine, and `hub status --json`, now say why the Base Branch of
  another machine did not follow: which machine, which branch, how far behind it is, the reason
  and what to do there. The machine sends the reason and a code in `has` (`not_followed`)
  whenever it appears, changes or goes away; the main machine translates known codes and shows
  an unknown code's reason. An older machine still gets the old hint, an older main machine
  ignores the new field, and `M` on the board shows the same reason and advice in English and
  Chinese.
- Boards can have their own `workspace_mode`, `[worktree]`, `[review]` and
  `[finalize]` settings under `[boards.<slug>]`. The sections are merged field
  by field over the global ones, and an empty string goes back to the default,
  so `agent = ""` in `[boards.<slug>.finalize]` turns the gate off for one board.
- Completion Reports: `item move KEY review --summary "..."` (or
  `--summary-file FILE`, `-` for stdin) moves an item to Review and stores what
  the agent did. `item show`, the TUI details and the review brief show the
  report. Once the item is in progress again it stays in the history only. An
  item that is already in Review takes a new report as well.
- An item that reaches Review only because its agent stopped or exited is marked
  as having no Completion Report: on the card, in the details, the Done dialog,
  `item show` (`completion_report.state` is `missing`), the review brief, `sync`
  and its notifications. The agent may only have asked a question.
- Worktrees are prepared before the agent starts, because a new one lacks
  everything Git ignores. If the main checkout has a `.worktreeinclude` (in the
  syntax of `.gitignore`), the ignored files it names are copied, without
  overwriting anything. Then the `[worktree] setup` command runs, for example
  `pnpm install`; boards can have their own. If a step fails or takes longer than
  `setup_timeout_secs` (default 600), no agent is started and the item stays in
  Ready. The error shows the end of the command's output, and the item's history
  keeps it as a `preparation_failed` event. Every start does all of this again.
  The TUI shows the current step on the card and the CLI prints it to stderr.
- An agent's status reaches the board as soon as it changes, even while neither
  the TUI nor `sync --watch` runs. The plugin has an event hook for Herdr's
  `pane.agent_status_changed`. Agents that do not work on a board cause no
  write, even if they have the pane id of a linked agent in another Herdr
  session. Simultaneous events apply a change only once. Herdr reports no change
  when the pane of a working agent is closed; the next sync notices.
- `item rework KEY "reason"` (or `--from-file FILE`, `-` for stdin) returns an
  item from Review for Rework in one step: it moves the item to In Progress,
  tells the Developer Agent why and keeps the reason in the item's history. If
  the agent is gone, a new one starts where the work is, in `worktree` mode in
  the same worktree, with every reason so far in its brief. The item stays in
  Review if the agent is Waiting for Approval, if a review or finalize is
  pending, or if the reason cannot be delivered. In the TUI `w` does the same: it
  opens a form with what the Reviewer said, which checks failed or why the merge
  failed, to edit before sending. The history tells a Rework by a human
  (`rework_requested`) from one by Automatic Review (`auto_rework_requested`).
- Custom briefs can place the earlier reasons with `{rework_reasons}`; they are
  appended to a brief that omits it.
- The database is backed up before its schema is upgraded, because an upgrade
  cannot be undone. The backup is a complete SQLite file in the state directory,
  such as `scrum-v20-20261226-153000.db`; the newest three are kept. If it cannot
  be made, the database is not upgraded and the error says why. `docs/updating.md`
  explains how to go back to an older version with it.
- Follow-ups: a Reviewer or a Developer Agent can leave what is worth handling later but
  does not stand in the way of accepting the item, such as a suggestion or a known
  limitation, with `--follow-up "..."` (repeatable) on `item review finish` with an
  approval and on `item move KEY review --summary`. The task and review briefs say when to
  use it. Until now this was only in notes, which nobody reads once items are accepted
  automatically.
- `item show` (`follow_ups` and `follow_up_of` in `--json`) and the TUI details show the
  follow-ups of an item with who left them and what became of them. The Sprint Review
  lists those of the sprint that nobody has decided about.
- `O` in the TUI, and `follow-up list`, list the open follow-ups of the board. `n` or
  `follow-up file ID` puts one into the Product Backlog as an item that says where it is
  from, once at most; `x` or `follow-up dismiss ID` marks it as not to be done. Only you
  do that: nothing is created by itself, and a follow-up never counts as your turn.
- The database moves to schema v31 for the follow-ups. Backups carry them, and older
  backups can still be restored.
- The TUI header shows how many items wait for you, such as `⚠ your turn: 3 (y)`, at any
  width and whatever is on screen. `y` selects the next one, in another column if
  necessary, and clears a filter that hides it. It goes by the same rules as the
  notifications, but needs no setting, and an item counts until you have dealt with it.
  An agent, Reviewer or Finalizer that is Waiting for Approval counts right away. What
  somebody is at work on does not count, nor does an item that you blocked yourself.
  The database moves to schema v29 to record what you did yourself, and backups carry it.
  What happened before the upgrade, or is in an older backup, does not always tell who did
  it. A block then counts as yours, and a Completion Report as the agent's if the item had
  one.
- `o` in the TUI lists all boards that are not archived, with the active sprint, its
  points and days left, what is in progress and blocked, and how many items wait for you
  there. Boards with something for you come first. Enter changes to the selected board
  within the same pane, and the plugin's shortcut finds that board from then on. Each
  board keeps its filter, marks and drafts. What a start, a merge or an agent comes to
  while you are on another board is shown once you are back on the board that it belongs
  to; until then the status line says what goes on there.
- The TUI header says how many items wait for you on other boards, such as
  `other boards: 2 (o)`. If you have several boards, a narrow header gives up the names of
  the view and the sprint before that of the board.
- `herdr-scrum boards` prints the same numbers in a second line for each board. With
  `--json` they are `sprint` (`null` without an active one), `in_progress`, `blocked` and
  `your_turn`.
- The TUI header shows how much of the sprint is done, such as `12/40pt`, with the same
  points as the burndown and `sprint close`. A sprint without any points counts its items:
  `3/5 items`. A past sprint that you view with `V` shows what it came to when it ended.
- Cards in In Progress, Blocked and Review show for how long the current step has gone on,
  such as `12m`, `3h` or `2d`: since the last change of the status, or since the start of
  the checks, the review or the merge that is under way. It goes on by itself. A column
  that is too narrow leaves it out, and keeps the key, the points and the priority.
- `D` in the TUI shows the changes of the selected item: it runs `[ui] diff_command`
  in a Herdr pane over the board, by default `git diff {base}...{branch}`. The command
  can also use `{worktree}`, `{key}` and `{board}`. `docs/review-and-merge.md`
  shows how to comment on the diff with `plannotator-tui` and send the comments back as
  Rework. For a Done item that the finalizer merged, it shows what the merge brought in.
  Its worktree is gone by then, so the default runs if your command uses `{worktree}`.
- `[review] auto = true` starts Automatic Review, for all boards or for one under
  `[boards.<slug>.review]`. It is off by default. An item that is moved to Review
  explicitly, normally with a Completion Report, has its Definition of Done checks
  run right away in a Herdr tab of its own, and then a Reviewer judges it. If the
  Reviewer rejects it, the item goes back to its agent for Rework, with the note as
  the reason. A failed check does the same with `enforce = "block"`; with `warn` the
  Reviewer gets the results in its brief. An approved item waits for you to accept it.
- Automatic Review returns an item `[review] max_rework` times in a row (default 2). A
  Rework by you starts the count again. It leaves the item in Review and notifies you
  once when the limit is reached, when the agent reports without a new commit since
  the Rework, when the Reviewer ends without a verdict, or when a step fails. The card
  then says `⚠ needs you`; the details and `item show` (`auto_review` in `--json`) say
  why, and the history keeps it as an `auto_review_stopped` event.
- When Automatic Review stopped because the Reviewer gave no verdict, you can return the
  item, accept it or start another review right away, in the TUI and the CLI. That
  cancels the open review. Until then a late verdict still counts.
- An agent that merely stopped does not start Automatic Review. If the sandbox of an
  agent or a Reviewer cannot reach Herdr, the next sync takes the next step.
- Automatic Acceptance: with `[review] auto_done = true` next to `auto = true`, an item
  that the Reviewer approved is accepted as if you had pressed `d`, so that it gets from
  the agent's report through the checks, the review and the finalizer to Done without
  you. Work then reaches the Base Branch before you have looked at it; ADR 0003 says why
  and at what price. Both settings are off by default, and a board can turn either off
  under `[boards.<slug>.review]`. Pushing and starting the next item stay with you.
- Only the commit that was reviewed is accepted automatically. After a new commit, with
  uncommitted changes in the checkout, in a repository without a commit, or when
  accepting or merging fails, the item stays in Review and you are notified once why.
  What you do with the item before that comes first, and what was approved before you
  turned `auto_done` on still waits for you.
- An item that was accepted automatically and cannot be merged without a change to its
  code goes back to its agent for Rework by itself, with the finalizer's note as the
  reason. That is so when the tests fail on it together with the Base Branch, or when it
  is not obvious how to resolve a conflict; the finalizer says so with `item finalize
  fail --needs-rework`. The agent first merges the Base Branch into the item's branch, and
  after its report the item is checked, reviewed and merged again. This counts towards
  `[review] max_rework`: when no Rework is left, the item stays in Review and you are
  notified once. Other failures stay with you, as does the merge of an item that you
  accepted, and `item review cancel` keeps an item in Review that is about to be returned.
- An item that depends on unfinished ones is not accepted automatically either; the
  notification names them. `d` does not check dependencies, as before.
- The history (`auto_accepted`), `item show` (`automatic_acceptance` in `--json`) and the
  TUI details show that an item was accepted automatically, and which commit had been
  approved. The review brief tells the Reviewer that nobody looks at the work after it.
- `item review cancel` also stops an acceptance that is about to happen without you. Once
  the finalizer has started it fails and points to `item finalize cancel`, which stops
  the merge.
- After a Rework the review brief lists why the item was returned since it was last
  accepted, by you or by Automatic Review. The Reviewer checks these reasons first, and
  then whether the Rework broke anything else.
- `item show` (`review` in `--json`) and the full TUI details (`Enter`) have a section for
  the review, with the Reviewer's whole note. The history no longer repeats that note.
- A Finalizer that ends its turn without `item finalize finish` or `fail`, for example
  with a question, needs you now: the item used to look like it was being merged for good.
  The card says `⚠ needs you`, the details, `item show` and `item finalize show` name the
  Finalizer and say how to go on, and with `[notifications] enabled = true` you are told
  once. It makes no difference whether you or `auto_done` accepted the item. A late result
  still counts, and if you answer the Finalizer, the card says `finalizing` again.
- You can accept, return or review an item whose Finalizer has stopped right away, in the
  TUI and the CLI, without `item finalize cancel`. That ends the old merge.
- `item show --json` has the current merge in `finalize`, with the time at which its
  Finalizer stopped in `stopped_at`; the history has a `finalize_stopped` event.
- The review brief has the results of the Definition of Done checks, if they ran since
  the item entered Review.
- The Reviewer gives a verdict on every acceptance criterion, not only on the entries
  of the Definition of Done. Each Markdown list item in the acceptance criteria is one
  criterion; without a list, the whole text is one. The review brief numbers them, and
  `item review finish --criteria-json` records the verdicts. An approval that leaves a
  criterion unmet or without a verdict is refused, whatever `[dod] enforce` says.
- `item show` (`criteria` in `--json`), the TUI details and the Done dialog show the
  verdict on each criterion with the Reviewer's note. Unmet ones are part of the reason
  for a Rework. The Done dialog lists the criteria without a review as well, and
  scrolls with `j` / `k` if it does not fit. Long criteria, DoD entries and notes are
  wrapped by display width and aligned with their text, in Chinese too.
- `item check KEY` runs the Definition of Done checks of an item that is In Progress or in
  Review by hand, whether or not Automatic Review is on. Before the report it says so if the
  results will not count, because the checkout has uncommitted changes. It exits with an
  error if a check fails, or if there is no result because the item was moved away or
  reported on another commit meanwhile.
- `item show --json` has the state of the checks in `check_round`, the commit they
  ran on in `dod.checked_commit`, and for each failed entry `check_failure` with
  the command, its exit code and the end of its output.
- `item focus KEY` jumps in Herdr to whoever is working on the item, as `f` does
  in the TUI.
- When a sprint closes while the TUI is open, with `X`, from the CLI or because it
  was overdue, the board asks whether to hold its Sprint Review now, and then its
  Retrospective. Both can be skipped; `I` and `T` open them later.
- `T` in the TUI opens the Retrospective: the sprint's data, what was returned
  from Review or blocked, the time in each stage, and your notes. `d` has the
  planner backend draft the notes from the board's records, `e` opens them in
  `$EDITOR` and `w` writes the document. A draft has to go through the editor
  before it can be written, and only the actions you select become `improvement`
  items in the Product Backlog.
- `retro write --draft` does the same in the CLI. Without a terminal, or with
  `--json`, it only prints the draft. `retro write --from FILE` (`-` for stdin)
  takes edited notes; actions marked `[x]` go into the Product Backlog.
- `watch install` has launchd (macOS) or a systemd user timer (Linux) sync every
  board once a minute and run the Facilitator, which so far only ran inside a
  `sync --watch` that you had to keep open. Plugin updates move the timer to the new
  version, so it is installed only once. `watch status` shows whether it works and
  when it last ran, and `watch uninstall` removes it.
- With `[notifications] enabled = true` you are also notified when an item was approved
  and waits for you to accept it, when a review that you started ends with a rejection
  or without a verdict, when a merge fails and the item is not returned for Rework
  automatically, and when `auto_done` could not accept an approved item (a new `auto_done_failed` event in the history). When an agent reports
  completion, without Automatic Review, or runs `item block`, that command notifies you.
- The Facilitator also escalates a Reviewer or Finalizer that has been Waiting for
  Approval for too long. Their items stay in Review meanwhile, so nothing showed it.
- The Facilitator notifies you once a day that the active sprint is overdue, until you
  close or cancel it. With `[sprint] auto_close = true` it does not.
- `doctor` shows the state of the background timer. It warns when the Facilitator is
  on for a board while neither the timer nor a `sync --watch` runs it.
- The Retrospective document has new sections: *Rework* with the reasons, *Time in
  each stage*, and the unfinished items that went back to the Product Backlog,
  whose impediments used to be missing.
- A board that is open during a plugin update says so from its next refresh on, in the
  frame below the status line: `New version · press q and reopen the board`. It goes on
  with the old version until then, and never quits by itself. A narrow pane shows a
  shorter text. Builds that Herdr did not install do not show it, and installing the same
  commit again does not count as an update.
- `a` in the TUI chooses what the selected item depends on, which used to need `item
  depend` and `item undepend`. It lists the other items of the board with key, status and
  title. Type to filter them, also in Chinese, and press `Space` to add or remove a
  dependency; it is saved at once. The key of an item, such as `S-3`, puts the cursor on
  that item, even if others that match, such as S-30, are further up. A dependency that
  would close a cycle is refused with the reason. The key can be changed as `depend` under
  `[keys]`.
- `P` in the TUI moves all marked items into the active sprint, or back to the backlog if
  they are all in it. It says how many were moved, and how many were skipped and why. As
  before archiving, items that already entered the flow only leave the sprint after a
  confirmation. Without marks `P` works as before.
- A review or a merge that goes on can be cancelled in the TUI. While an item is being
  reviewed, `v` shows who the Reviewer is and for how long it has been at work; while it
  is being merged, `d` does the same for the finalizer. `c` cancels it once you have
  confirmed that with `y`, and `f` goes to the agent. The result is the same as with
  `item review cancel` and `item finalize cancel`: the item stays in Review, and you can
  have it reviewed again, accept it or return it right away. If the review or merge ends
  while the dialog is open, nothing is cancelled. The TUI used to send you to the command
  line for this.
- `--version` and `doctor` show the commit that the build was made from, such as
  `herdr-scrum 0.3.0 (6f2e672)`, so you can tell whether an update of the plugin has
  arrived. The number is still the second word. Without Git information only the number
  is shown, and a debug build shows `(debug)`.

- A board without any item says in its middle how to begin: `n` creates an item, `G` plans a
  sprint with the planner and `?` shows all keys. If you have changed these keys under
  `[keys]`, it names yours. It is gone once the board has its first item. If the filter hides
  every item in the view, the board says that instead, with the key that clears the filter.
  Until now the columns only said `empty`.
- `boards` marks a board whose directory no longer exists with `(missing)`
  (`repo_missing` in `--json`), and `doctor` warns about it and says what to do; the hint runs
  `herdr-scrum item list --sprint current` where the repository is now.
- `boards delete SLUG|ID` deletes a board with all its data; until now a board could only be
  archived. It shows the board and asks for its slug, unless you pass `--yes`. With
  `[backup] dir` set it writes a last backup first and says how to restore it, and
  `--with-backups` deletes the automatic backups of the board instead. What you wrote in
  your editor about the board and could not save goes as well, and is listed before the
  question. While an item is linked to an agent, is being checked, reviewed or merged, or
  waits in the merge queue, or while such a text is open in an editor, nothing is deleted.
  The repository with its branches and worktrees stays as it is.
- A window whose board is deleted says so. From there, `o` goes to another board and `q`
  quits. Without this it would look like an empty board, and later show and change the
  items of a new board that has got the same number in the database. To tell the two apart,
  `created_at` of a new board has microseconds, also in `boards --json`. The shortcut does
  not bring such a window for the next board of the same repository, but opens another one,
  until you go to another board in it.
- `sync --watch` ends when its board is deleted: it says so at the next poll and exits with
  status 1. It would go on with the new board that has got the same number, under the name
  and with the settings of the old one. With `--all-boards` it goes on with the others.
- Items can start by themselves. `item start S-1 S-2 S-3 --queue` starts what can start now
  and puts the rest into a start queue. Each of them starts once everything it depends on is
  Done and fewer items are In Progress than `[wip_limits] in_progress` allows; without that
  limit only the dependencies count. The first in the queue starts first, but one that waits
  for a dependency lets later ones pass. Items that nobody has queued never start by
  themselves. The card, the details and `item show` (`queued_start` in `--json`) say what an
  item waits for, and it is not your turn meanwhile. `s` and then `c`, or `item unqueue`,
  takes it out of the queue. If its agent cannot be started, or an item it waits for is
  cancelled, it stays Ready, leaves the queue and is your turn, and you are notified once with
  the reason. The queue is in the database, which moves to schema v33, and needs no open
  board. Without `--queue`, `item start` works as before, and its error names the option.
- The Agent Skill says how an agent splits what you want into items: it proposes a machine for
  each, shows you one table, writes nothing before you confirm, and then queues all of them at
  once. The board starts them from there, so the agent need not stay. It works without a hub as
  well.
- The mouse selects everywhere, not only cards. A click on the title of a column or below
  its cards returns to the card you had selected in it. In an overlay, it selects an entry
  or a field, and a double click does what Enter does there: it moves the item, switches to
  the board, or opens the options or the editor of a field; in the list of dependencies it
  adds or removes one, and in the Retrospective it marks an action for the Product Backlog
  or takes the mark away, like `Space`. A click outside an overlay, or on a question, a
  chart or the rest of a text, changes nothing. The help (`?`) lists it, unless
  `[ui] mouse = false`.
- Items can be assigned to one of your machines, by a name such as `mini`. The card shows it
  below the title, as `▣ mini`, each machine in a colour of its own, and so do the details,
  `item show` and `item list`. `M` on the board assigns the selected item or all marked ones:
  choose a machine that the board has used, type the name of a new one, or cancel the
  assignment. In the CLI that is `--machine NAME` for `item new` and `item edit`, and
  `item edit --clear-machine`; the items of a `plan` can have a `machine` as well. `/` and
  `item list --machine NAME` find the items of a machine, and the swimlanes can be grouped by
  it. The history has every change. `item list --ready` leaves an assigned item out, because it
  is to be done elsewhere. A board without any assignment looks as before. The database moves to
  schema v35, in which existing items have no machine.
- Your computers can know of each other through a hub, a small service that you run
  yourself. `hub connect CODE` connects this one (`-` reads the code from the standard
  input), `hub status` shows each machine with its system, its version and whether it is
  online, `hub invite NAME` makes the code for another computer, and `hub revoke NAME` and
  `hub disconnect` end it. `docs/machines.md` has the steps and the supported systems.
- In a terminal, the hub is reached through the proxy that the shell names in `ALL_PROXY`,
  `HTTPS_PROXY` or `HTTP_PROXY`, also a SOCKS one, except for what `NO_PROXY` lists.
- While this computer is connected, items can only be assigned to machines that the hub
  knows, `M` shows which of them are online, and an item that is assigned to this computer
  can be started here. Items with another name keep it and are marked `not registered`.
- The background timer tells the hub every minute that this computer is online, after it has
  synced the boards. A hub that does not answer costs it 5 seconds at most. `doctor` finds a
  hub that cannot be reached, a revoked token, versions that do not fit and clocks that
  differ by more than 5 minutes.
- What happens on another machine reaches this computer within seconds instead of a minute:
  a process, the live connection, stays connected to the hub. An open board shows at once
  when a machine goes online or offline. `watch install` installs it next to the background
  timer if this computer is connected, and `hub connect` adds it to a timer that is there
  already; `watch status` and `doctor` show whether it runs, and `hub status` since when it is
  connected and what went wrong last. It connects again by itself, moves to the new version
  after an update, and `hub disconnect` and `watch uninstall` remove it. Without it, the timer
  does the same every minute.
- `hub status`, `doctor` and `M` on the board say which machines are online but up to a minute
  late, because they have had no live connection for two minutes. The commands also say what to
  run there, and `hub status --json` has `without_live_connection_since`. The hub has to be of a
  version that knows this. The database moves to schema v50.
- The token and the signing key are only in `hub.json` in the state directory, which only
  your user can read, and in no backup, log or output. Without a connection, herdr-scrum
  sends no requests. The database moves to schema v36 for the list of the machines.
- `boards share` shares a board with your other machines through the hub, and `boards
  unshare` ends that and has the hub delete what it has. `boards`, the header and the list of
  all boards say which ones are shared.
- `boards join`, in a clone of the same repository on another machine, has the shortcut open
  the shared board there, and `boards leave` ends that. It finds the board by the first commit
  of the repository, and is refused in another repository, in a shallow clone, and where the
  repository already has items on this computer. The header says that the board is read-only,
  whose it is and how old: `read-only · main machine mac · 3s ago`. While it is open, changes on
  the main machine appear within seconds, and the selected item and open details stay. When the
  main machine or the hub is away, or nothing here gets new copies, the header says so and the
  status line says what to run. Every key and command that would change something is refused
  and names the machine to do it on. Commands that read use the copy and say on stderr from when
  it is. Agents, reviews, queues, notifications and the end of the sprint stay with the main
  machine, also for `watch run` and the event hook. A copy that is damaged, older or wrongly
  signed is not used. One from a newer herdr-scrum is not opened, and the board names both
  versions. The database moves to schema v40. Boards that are not joined work as before.
- Commands that read a joined board, such as `item list` and `item show`, and `boards` get its
  newest copy first, whether or not the board is open there. They wait up to 3 seconds for the
  main machine to make or confirm one. On stderr they say that the board is up to date, or from
  when it is and why there may be newer changes, such as `mac has been offline for 5m`.
  They do not wait for a main machine that is offline or a hub that is out of reach. Output with
  `--json` stays the same, and commands on other boards send no requests.
- A computer that has joined a board starts agents for the items that the main machine
  dispatches to it. Each works in a worktree of its own, from the commit that the main machine
  names, also where the clone is behind and `workspace_mode` is another one, and several start at
  the same time. The Definition of Done, the language and the setup come from the main machine,
  unless `[boards.<slug>.worktree]` there has its own setup; `[agent_args]` are always those of the
  computer itself. The main machine hears that the agent has started, or why not: no open Herdr
  session, a setup that failed, or a start that was interrupted. `item show`, `item check`, `item
  block`, `item unblock` and `item move KEY review` work on the item there if the agent runs them,
  although the board is read-only, and `sync` follows the agent. `docs/machines.md` says what a
  computer needs before it gets items. The database moves to schema v43.
- While another machine has a shared board open, the live connection sends the hub a signed
  copy within seconds whenever the board has changed, and without it the background timer does
  once a minute. The copy has only this board and no tokens, and an interrupted upload goes on
  where it stopped. `hub status` shows when the last copy arrived and why one did not. Boards
  that are not shared never leave the computer, and a slow hub never holds up the board or a
  command. The database moves to schema v37.
- Machines that share a board can tell each other what they need to know, with signed messages
  through the hub. A message is written together with the change that it is about, waits in the
  database while the hub does not answer, and has its effect exactly once on the other side,
  even if a computer is switched off in between. With the live connection it arrives within
  seconds, also while a large copy is on its way. What cannot be handled yet only holds up
  messages about the same item. One that somebody has changed is dropped, and you are told
  once. `hub status` shows how many messages the hub does not have yet, since when, and what
  went wrong last. The database moves to schema v39.
- `item start S-12 --on mini` assigns an item to another machine that has joined the board and
  starts its agent there. Items that are assigned already start on their machine with a plain
  `item start` and with `s` on the board, also several at once; the dialog says where each of
  them starts. The agent gets the text of the item, the commit that the base branch is at here,
  and the Definition of Done, `setup` and language of this computer. Only the commits that the
  other machine lacks are sent. The item stays Ready, with `▣ mini · starting` on its card,
  until the agent is at work, and cannot be started twice. It is refused right away if the
  machine is offline or has not joined the board. If nobody there picks it up within two
  minutes, or the agent cannot start, the item stays Ready, it is your turn, and you are told
  once why; nothing is tried again by itself. `item show --json` has the new field `dispatch`,
  and so do the items of `item list --json` that have one. Items that are not assigned to another
  machine start as before. The database moves to schema v44.
- The Base Branch of a shared board is the same on every machine that has joined it. New commits
  on the main machine, from merged items or your own, are in the other clones within seconds
  with the live connection, and within a few minutes without it. Each machine only gets what it
  lacks, and one that was off gets all of it at once. The branch there is fast-forwarded with the
  files of its checkout, but only if that takes nothing away from you. With uncommitted changes,
  untracked files in the way, an unfinished merge or rebase, commits of its own, or after the
  history was rewritten on the main machine, it stays as it is. The commits are at `hub/<branch>`
  then, and it follows by itself once nothing is in the way. `hub status` shows on the main
  machine which ones are up to date or how many commits behind, and on the others why the branch
  stays as it is, also with `--json`. `hub follow` has it follow at once. Nothing is pushed to
  GitHub, and nothing is read or sent for boards that are not shared. The database moves to
  schema v42.
- The main machine of a shared board shows how the agent of an item is that works on another
  machine. That machine says within seconds when the agent works, stops, exits or is Waiting
  for Approval, and when somebody there runs `item block` or `item unblock`. The item follows
  that as it follows an agent on this computer, so cards, details, `standup` and the count of
  what waits for you include it. Notifications and Escalations name the machine: `its agent on
  mini is Waiting for Approval`. In `sync --json` such a change has a `machine`. While the
  machine is offline the item stays as it is, and catches up afterwards. The database moves to
  schema v45.
- While a machine is offline, the cards of the items that are In Progress or Blocked on it
  say so, as in `▣ mini · offline 5m`. After 30 minutes the status line names the machine and
  these items, and the Facilitator sends one notification about them, once until the machine
  was back. The items keep their status, machine and place in the WIP limit, and are not your
  turn. While this computer does not reach the hub itself, it shows and reports nothing.
- What an agent has finished on another machine comes back to the main machine by itself, where
  the item is reviewed, accepted and merged like any other. The agent reports with `item move
  KEY review --summary` as usual, once everything is committed, and can then end. The report
  has the commits, the results of `item check` and the follow-ups, and waits while the hub does
  not answer. On the main machine the commits go to the item's branch, in a worktree that is
  prepared in a tab of its own, so that several reports do not wait for each other. This also
  goes for boards in `shared` or `per-item` mode. Checks that have passed on the other machine
  are not repeated for that commit, and the details say where they ran. While an item is at
  another machine, `item check` is refused here and names it. If a report has to wait, the
  details, `item show` (`arrived_report`) and a notification say why, and `item take-in KEY`
  tries again at once. If the worktree cannot be prepared, the item is in Review and waits for
  you. A report that comes after you have taken the item back changes nothing; the history says
  where its commits are kept. The database moves to schema v46.
- An item that another machine has worked on goes back there for Rework, whoever returns it: you
  with `item rework` or `w`, Automatic Review, or a merge that has failed. The agent there gets
  the reason, or a new one starts in the same worktree, and the next report is reviewed like the
  first one. Commits that only the main machine has, such as a merge of the base branch, get there
  before the agent goes on. A machine that is offline gets the reason once it is back. If no agent
  can go on, the item is in Review again, and a notification and the history say why. In `item
  rework --json`, `machine` names the machine.
- Once an item is Done or cancelled, the machine that has worked on it ends the agent and removes
  the worktree and the branch there. What was not committed or not reported stays, and that
  computer says so. The database moves to schema v48.
- If the hub has lost the commits that come with an item or a Rework, the main machine hears of
  it and no longer waits for the agent to start. What has come back and cannot be taken in, for
  example because the worktree has uncommitted changes, now counts as your turn.
- `item prompt` and `p` reach an agent that works on another machine. They return at once and say
  which machine it is, as in `sent to mini, where the agent of S-12 works`, and for how long it
  has been offline. The messages arrive there in their order, each of them once, even if a
  computer is switched off in between. If the agent cannot get one, because it is Waiting for
  Approval, has exited or its Herdr session is not open, the board and a notification say so,
  the history has the reason (`prompt_not_delivered`), and `p` brings the text back; it is not
  sent again by itself. `D` says that the code is still there until its commits have come. For
  agents on this computer nothing changes. The database moves to schema v47.
- `f` and `item focus` also show an agent that works on another machine: Herdr moves its focus to
  the agent there, and the board says which machine to select in Herdr's sidebar. This works on
  the main machine and on every machine that has joined the board, also for an agent on a third
  one. If that machine is offline, has an older version or no open Herdr session, or if the agent
  has exited, they say so. The board does not wait for it, and what is not answered within 30
  seconds does not move the focus later. All machines involved need this version.
  `docs/machines.md` has the details. The database moves to schema v62.
- `item take-back KEY`, or `M` on the board, takes an item back from the machine that works on it,
  also while that one is offline. The item is Ready and not assigned, so it can start here or go
  to another machine. The other machine stops the agent once it hears of it, and keeps the
  branch, the worktree and the commits that have not come back; late reports have no effect. The
  board asks first, and says whether the machine is online and where the commits stay. Closing or
  cancelling a sprint takes back what is not finished. While items are at another machine, `boards
  unshare`, `hub revoke`, `hub disconnect` and `boards leave` are refused and name them. `hub
  disconnect --force` is the way out when the main machine or the hub is gone for good.
- What an agent on another machine has not finished yet is saved on the main machine every few
  minutes, also what is not committed, so that the work can go on elsewhere if that machine goes
  away. The agent does not notice: its branch, its files and what it has staged stay as they are,
  and no Git hook runs. The details, `item show` (`saved_progress`) and the question before
  `item take-back` say from when it is and whether something was not committed. When you take the
  item back, or close or cancel its sprint, the saved commits go on its branch, and a machine
  that is online then sends its last state as well. Files that Git ignores are never sent, and no
  more than 16 MB at a time; `hub status` says what was left out. Both machines need this version.
  The database moves to schema v52.
- `[wip_limits.machines]` gives a machine a limit of its own for In Progress, such as
  `mini = 2`. This computer can be named there as well.
- `item start --queue`, and `s` on the board, take items that other machines work on, also
  together with `--on NAME`. Each is sent to its machine as soon as what it depends on is Done
  and that machine is online and has room, and its worktree there has the merged work it depends
  on. A machine that is full or offline holds up only its own items. While it is offline, they
  wait and it is not your turn; after 30 minutes the Facilitator names them too. If an item
  cannot start there, it leaves the queue, you are told once, and the next one follows. The card,
  the details, `item show` and the dialog say what each item waits for. `item unqueue`, or `s`
  and `c` on the board, also calls off an item that was sent but has no agent yet; it stays
  assigned. The database moves to schema v49.
- The history in the details of an item says why a queued start has failed.
- An item that is started again goes on with what somebody has already done on it, on every
  machine: the commits on its branch, and the changes that are not committed. Before, an agent
  here was not told of them, and one on another machine began from scratch. `item start --on` now
  sends them along, still uncommitted, and leaves the worktree here as it is. The brief says on
  which machine that was, where to look first, and why the item was returned if it was; a custom
  one can place this with `{earlier_work}`. Nothing is overwritten: what only the other machine has
  is kept there at `refs/scrum/kept/`, and the history says where. A machine with an older version
  does not start such an item, and you are told to update it. `item start --json` has the new
  field `earlier_work`.
- `,` on the board opens the config file of this computer in your editor, also on the board of
  another machine. What you have changed counts as soon as you are back. If there is a mistake
  in the file, the board keeps the settings it has and says in which line it is; if a setting
  only counts when the board opens, such as the theme, it says that too. Without a file you get
  a template, which is only kept if you change it. `edit_config` under `[keys]` changes the key;
  if you had bound another action to `,`, that one keeps it. For this and for everything else
  that opens an editor, the first of `nvim`, `vim` and `vi` that is installed opens if neither
  `$VISUAL` nor `$EDITOR` is set. It was always `vi`.
- `[machines.NAME]` in the `config.toml` of the main machine says which machines get new items. With
  `assign = false`, no item can be assigned to that machine or started on it, and what waits for it
  in the start queue is up to you; what is at work there goes on. `priority`, from 1 to 5, says which
  machine the start queue chooses first. `hub status`, `doctor` and the list of `M` show both.
- The start queue chooses the machine of items that have none, on a shared board on which a machine
  has a `priority` or this computer has `assign = false`: the first by priority that is online and
  has room, and with the same priority the one with the fewest items at work. `item start --queue
  --anywhere` asks for that without such settings. If no machine fits, the item waits for the first
  one that does. The card, the details, `item show`, the dialog and `--dry-run` say which machine it
  would be now, and the history says which one the queue chose. An item that you have assigned to a
  machine never goes to another one, and a start that fails is not tried elsewhere. The database
  moves to schema v53.
- `hub away NAME`, or `Ctrl-O` in the list of `M`, takes a machine out for a while: it gets no new
  items, and what is not finished there goes on at another machine from the last saved progress,
  with uncommitted changes and before everything else in the start queue. The command first lists
  the items. What no other machine takes, for example because it is too hard for them, stays.
  `--keep` lets the machine finish everything, and `hub back NAME` ends it. With
  `[machines.NAME] hand_over_after_mins`, that also happens by itself to items that the queue gave
  to a machine, once it has been offline for that long. Without it, items wait as before. The
  database moves to schema v54.
- `hub away` without a name says on the computer itself that it leaves, for example before you take
  a laptop along. The main machine hands its items over as for `hub away NAME`, and the command
  says that you can disconnect only once the hub has the last of the work. It waits for two minutes
  at most, and otherwise says what was not handed over, how much of it is saved, and what
  disconnecting comes to. `hub back` without a name says that it is back. Update the main machine
  first: an older version does not know the message. The database moves to schema v55.
- Agents say how far they have come. Their brief asks them to divide the work into 3 to 8 steps
  and to report after each with the new command `item steps KEY 2/5`. The details, `item show` and
  the JSON of `item show` and `item list` have the last report. Each round of work begins without
  any steps, and they are not part of the history. A report for which the agent had to get approval
  is not lost: it takes the item from Blocked back to In Progress. A custom brief gets the request
  appended, or in the place of `{steps_instructions}`. The database moves to schema v56.
- An item at another machine has the steps of its agent as well: the brief and the Rework message
  there ask for them, and the main machine and all that show its board have the bar, the details,
  `item show` and `--json` as for an agent of their own. While the checks run there, they say
  `checking` instead of `working`, and `check queue · 2 ahead` while these wait in the Check Queue of
  that machine; `item show --json` has it in `dispatch.check`. However fast the steps change, the
  machine sends at most one message in ten seconds because of them. If one of the two machines has
  an older version, the item looks as before. The database moves to schema v64.
- An item can say how hard it is to get right: `easy`, `medium` or `hard`, with `--difficulty`,
  in a plan and in the forms of the board. Cards mark easy (`▽`), medium (`◐`) and hard (`▲`)
  items, and the details, the form and the preview of a sprint plan have the word next to the
  mark. `item list --difficulty` filters by it, and the planner, `item refine` and the skill
  judge it. The database moves to schema v51.
- The help (`?`) explains the marks on the cards, such as `⛓`, `◎` and those of the agents, next
  to the keys. To make room for them, some keys that belong together share a line.
- Cards in In Progress, Blocked and Review name the kind of agent that works on the item, with a
  mark of its own, and what it is doing, such as `✳ claude · working`. The colour stands for the
  status. The kind is recorded when the agent is started, so it stays after the pane is closed
  and is there on other machines that show the board; for an item at another machine it is the one
  that you dispatched it with. It also stays when you return an item from Review and the new agent
  does not start: the details then call it the `last agent`. For agents that were linked by hand or
  started before the update, it is what Herdr says. While a review goes on, its line names the
  reviewing agent, such as `π pi · reviewing`. The details name the kind as well.
- A card in Review says how much its item changes, such as `diff: +131 -36`: the lines that the
  commits on its branch add and remove, as `D` shows them. The details add the number of files.
  Git counts them in the background, and only again once the branch or its Base Branch has moved.
  To find that out, a refresh starts Git twice, however many items are in Review.
- Cards in In Progress and Review have a bar that says how far the item is, such as
  `━━━━━━━──── 3/5`, in the colour of its priority. In Progress it has the steps that the agent
  reports, and is empty and without a number as long as there are none. In Review it has the stages
  up to Done that the board has: the checks, the review, and the acceptance with the merge. The
  details and `item show` name the next one: `stage: 1/3 · next: review`. `item show --json` has it
  in `stages`.
- Cards say what kind of work an item is, before its title: `feature`, `fix`, `infra`, `task`,
  `spike` or `improve`. The details, the forms, the preview of a sprint plan and the swimlanes
  use the same names. The commands, JSON and the database keep `story`, `bug` and `improvement`,
  and `--kind` and plans also take `feature` for `story` and `fix` for `bug`.
- The new kind `infra` is for changes to tools, CI, builds and deployment. Update your
  other machines before you give them such an item: an older version does not start it, and the
  history of the item says why. Nor can it restore a backup with one. The database moves to
  schema v57.
- `doctor` shows the version of Git, and warns if it is older than 2.30. `docs/machines.md` names
  this version among the supported systems.
- `[dod] max_running` limits how many items a computer checks at the same time, whichever boards
  they are on. The others wait in the Check Queue, first come, first served: `item check`,
  Automatic Review, and an acceptance that still has something to check. The card says
  `check queue · 2 ahead`, the details and `item show` `queued to be checked`, and `item show
  --json` has the number in `check_round.ahead`. The time in the queue does not count towards
  `timeout_secs`. A run that is stopped or killed lets the next one go on at once. An agent that
  ends its turn while its checks are queued has not stopped; its status is `queued`. Each machine
  goes by its own setting, also for items that another one has given to it, and `doctor` shows it.
  Without the setting nothing changes. Before you set it, reopen the boards that are still open
  from before the update: an older version cannot read a configuration with this setting, and
  after two minutes it takes queued checks for interrupted ones.
- `[review] fallback_agent`, also under `[boards.<slug>.review]`, names the agent that
  reviews while Codex is short of its quota. The quota is looked up each time a Reviewer
  starts: from 90% of the 5-hour or weekly quota on, the fallback reviews, and once it is
  renewed Codex does again. If it runs out during an automatic review, the fallback reviews
  the same commit at once, without a Rework or a notification. An agent that you choose
  yourself always reviews. `item show`, `item review show` and the details name the kind of
  the Reviewer, and with the history they say why it is the fallback and when the quota is
  renewed; `doctor` says who would review now. Without the setting nothing changes.

### Changed

- In the review brief, each line of the Completion Report has a `>` in front, and a line says where
  the report ends. What looks like a heading or an instruction in there no longer passes for a part
  of the brief.
- The briefs of Reviewers and Finalizers have all their rules, each of them once, and the skill
  only points there instead of repeating them. New in the briefs: go on within a minute after a
  test has ended; stop if a command says that nothing is pending any more or that the token does
  not match, and as a Finalizer do not merge anything then; stop if the item is not prepared ahead
  any more; a Finalizer may ask the human a question before it records a result. An agent that
  goes on with earlier work says in its summary what it has left out. The brief of a Reviewer no
  longer asks for a final message that nobody reads, and the brief of a Finalizer says what
  `finish` does as it is for the item: whether it merges, and what happens if the item is prepared
  ahead.
- The task brief and the Rework message say each rule once. In `worktree` mode the Definition of
  Done in the brief no longer has the check commands, but marks the entries that `item check`
  checks; in `shared` and `per-item` mode, where the agent runs them itself, they are still
  there. What to do after a failed check, to report right away once all have passed, and which
  tests to run are no longer repeated. The brief no longer says that a human will accept the
  item, which is wrong with `review.auto_done`. Custom briefs still get the parts that they
  leave out.
- `item check KEY` stops at the first check that fails, also on a timeout or when it cannot
  run, instead of running the rest, unless `--all` is given. The output names the checks that
  did not run and the one that stopped them, and gives the `--all` command. A check that did
  not run has no result: it counts neither as passed nor as failed; `item show`, `item show
  --json` (`check_passed: null`) and the details show it as `[ ]`. `item check --json` lists
  them in `not_run`. The total on the last line of the output and the one in the item's history
  count them as well, and the history note ends with `; not run: N` (`3 条没有运行` in Chinese),
  such as `2/6 DoD checks passed on 1a2b3c4; failed: clippy; not run: 3`; a run in which every
  check ran reads as before. Automatic Review's checks and those of accepting an item still run
  every check, so that the item goes back to its agent with all failures at once. The task brief
  says that `item check` stops at the first failure.
- The tests of a debug build no longer wait out fixed times that they do not check: the
  settle grace of agents, Reviewers and Finalizers, the interval between two copies of a
  shared board, the pace of the Live Connection, the time a step gives the Hub, how long an
  editor that ignores the hangup gets, how often a copy is looked for and the animations of
  the board can be made shorter with environment variables that only a debug build reads. A
  release build ignores them, and every default time stays as it was. New tests as a rule
  take at most a second as a unit test and three seconds as an integration test; see
  `AGENTS.md`, and `scripts/slow-tests.sh` lists the slowest tests, the time of each module
  and the total.
- `q` now does the same as `Esc` wherever you are not typing: each press steps back one
  layer, and only the outermost layer quits the board. On the board it clears the marks, the
  filter, an expanded column or a closed sprint chosen from the sprint history (back to
  Current work) before it quits. In an overlay without a text input it closes, in a selector
  it cancels, and in a confirmation it answers no and never yes. Where you type — a form, the
  filter, the planner, the feedback of the Sprint Review or a list with a search box — `q` is
  still the letter q and `Esc` closes, asking first when there is unsaved text. `[keys] quit`
  moves the rule to another key, and `Ctrl-C` still quits at once. The footer names what the
  quit key will do next, in English and Chinese, and no longer shows `Esc` and `q` as two
  hints for the same thing.
- On a narrow card, such as at 80 columns with a three-digit key, the difficulty mark now
  gives way to the priority when both do not fit on the first line. Where the priority fits
  next to the mark, or where not even the mark's space is enough for the priority, the card
  looks as before. The key is never cut, and `✓`, `⛓` and `◎` keep their order.
- A card in Review says right below what needs you what it does or waits for now, such as
  `merge queue · 2 ahead`, `check queue · 2 ahead`, `finalizing`, `reviewing` or `checking`,
  before the bar and the rest of the card, so it stays visible when a column cuts the card
  off. Completed stages such as `checks passed` stay at the end. A card in the Merge Queue no
  longer repeats that its agent is `idle`, nor does a Review card in the Check Queue repeat
  that it is `queued`. In a narrow column `merge queue · 2 ahead` becomes `merge · 2 ahead`
  and then `merge +2`, and `check queue · 2 ahead` becomes `check · 2 ahead` and then
  `check +2`, without cutting the number. Both queues have the same readable colour.
- An item goes to Blocked for as long as one of its agents waits for an approval or an answer,
  also from Review: its Developer Agent, its Reviewer or its Finalizer, here or on another
  machine. The card says which one waits and which key leads there, and once you have answered,
  the item is back in Review. Its checks, review, acceptance and place in the merge queue stay as
  they were, and a result that comes meanwhile counts. Until now such an item stayed in Review
  and only counted as your turn. `item list --status`, `item show`, `standup`, the reports and
  `--json` say the same, with the agent in `waiting`; a script that reads `status` gets `blocked`
  meanwhile. Without the Facilitator, `[notifications] enabled` now also tells you at once, and
  once, that a Reviewer or Finalizer waits; before, nobody did. The database moves to schema v61.
- `standup`, its `--json` and `t` on the board name the Machine of an item that another
  Machine works on, such as `Blocked (on mini)`, in both languages. Items worked on here
  say nothing; `machine` in `--json` is `null` for them.
- The selected card is highlighted as a whole, from one border of its column to the other.
  Only the text had the background, so its edge was ragged.
- The lists in overlays highlight the selected entry in the same way, in all of its lines:
  the move menus, the boards, the sprint history, the dependencies, the choices in forms, the
  follow-ups and the action items of the Retrospective. The text keeps its colours, such as
  the yellow of `your turn`, and `▸` marks the entry in the last two as well, which had `›`
  and no background.
- Each priority has a colour of its own, from a warm red for P1 to grey for P5: on the cards,
  in the details, in the form for a new item and in the preview of the planner. Items in Done,
  Cancelled and Archived keep the grey that all of them had, and the points and the time do
  everywhere.
- `item list` says which items are in the start queue: the new column `START` has `queued`, or
  `starting` while the agent is being started, and every item in `--json` has the
  `queued_start` of `item show --json`, also in `sprint current --json`. `item list --ready`
  leaves these items out, because an agent that looks for work could claim one, which took it
  out of the queue. `--status ready` still lists them. The columns stay aligned next to an item
  of the kind `improvement`, as they do now in the output of `plan`.
- `s` on the board queues marked items that cannot start yet instead of refusing all of them,
  and says before you confirm which start now and what the others wait for. Marked items that
  are in the queue already are listed as well and stay as they are; if all of them are, the
  status line says how to take one out. `s` keeps to `[wip_limits] in_progress`, which used to
  be only a warning there; `item start` without `--queue` still starts items past the limit.
- A board merges one item at a time. Items that you accept with `d`, `item move KEY done` or
  `item finalize start`, or that `[review] auto_done` accepts, wait in a merge queue while
  another one is being merged, and follow by themselves in the order in which they were
  accepted. They used to be merged at the same time: the first one to finish moved the Base
  Branch, and the others had to merge and test again. The details, `item show` and
  `item finalize show` say `queued to be merged` and how many items are ahead (`ahead` in
  `--json`), and the card `merge queue · 2 ahead`; it is not your turn meanwhile. An item is
  merged in its Herdr session, or by another one if that has ended. `d` and then `c`, or
  `item finalize cancel`, takes an item out of the queue. A merge that waits for you lets the
  next one begin. What was accepted automatically is checked again when its turn comes, and
  stays in Review if it has changed since the review. Boards do not wait for each other. The
  queue is in the database, which moves to schema v32, and needs no open board. Merges that
  are under way during the update end as usual.
- The due date on a card has its year only if that is not the current one, as in
  `due 12-24 · overdue`. With that it takes one line in a window that is 170 columns wide.
- The README has only the essentials: what the board is, how to install it, the first steps
  and the most used keys and commands. Everything else is in ten pages under `docs/`, in
  English and Chinese, to which the README links. New there is a table of all settings, and
  what happens if the configuration file has a mistake.
- The review brief has the Reviewer record a problem below the bar for a rejection as a
  follow-up, if it is worth handling later, and no longer as a suggestion in the note.
- The board and the CLI answer faster. Every call of `herdr` took at least 25 ms, although
  Herdr needs about 2 ms, and one operation often makes several. The board now goes on as
  soon as `herdr` has answered. The same goes for checks, the setup of a worktree and the
  planner, which could take 50 ms longer than necessary.
- Starting an agent takes five seconds longer: the board makes sure that it has no
  question of its own before it sends the brief.
- When an agent does not start or does not get its brief, the message gives the reason
  without the whole `herdr` command. The history keeps it as well, for an item in Ready
  as a new `start_failed` event.
- You are only notified when an item needs you, and only once, whether the event hook,
  the background timer, a TUI or a `sync` notices it first. Before, `sync` announced
  every item that it moved to Review or Blocked, and nobody did when an open TUI was
  faster. With Automatic Review on, an item that enters Review is no longer announced.
  With the Facilitator on, a Waiting for Approval is only announced once it has lasted.
  `docs/facilitator-and-notifications.md` has a table of what is announced and which
  setting turns it on.
- Notifications say what is needed, such as `S-1 needs you: approved and waiting to be
  accepted`, and are always titled `herdr-scrum · <board>`. `sync --notify` covers all
  that `[notifications] enabled` does.
- The board opens with the new view *Current work*: every unfinished item, and the
  Done and Cancelled ones of the active sprint. Before, it opened with the active
  sprint alone, which hid the Product Backlog, or without one with all items. The
  view follows when a sprint closes or starts, also from the CLI, another board or
  `auto_close`. Between sprints it leaves out only what finished sprints completed
  or cancelled, so a board without sprints shows the same as before.
- `V` lists *Current work* and *All items* above the sprints. What you choose there
  stays until you choose again or start a sprint on that board.
- The TUI header names the view before the Product Goal: *Current work*, *All items*
  or the sprint with its state. *All items* used to look like the active sprint.
- The TUI header always has room for the progress and the days left of the sprint at 80
  columns, where a long goal or name used to push the days off the screen. If not everything
  fits, it leaves out the dates first, then the Product Goal and the names of the board and
  the sprint. The days left are translated into Chinese now.
- A card in the Backlog column says `this sprint` if the item is already in the
  active sprint.
- The board is only drawn when something on it changes, no longer four times a second. With
  many items that took some CPU time even while nothing happened.
- Cards in the TUI take fewer lines and are easier to scan. The first line has the key,
  the marks, the points and the priority, in a shorter form if the column is narrow. The
  title follows, indented, on at most two lines; a longer one ends in `…`. Chinese titles
  fill a line before they go on to the next. The agent has a line with its status; its
  name is only in the details now. What needs you (`⚠`) comes right below the title,
  `⚠ not ready` included, and long lines are aligned when they wrap.
- The Done column of the TUI has the items completed last on top, and so has Done in the
  swimlanes. It went by priority and rank, so a finished item could end up far below. `[`
  and `]` do not reorder Done any more and say why. `item list` and `item rank` are as before.
- The Review column of the TUI goes by what is dealt with first: the item that is being merged,
  what is your turn, the merge queue, what is being checked or reviewed, and the rest. It went
  by priority and rank, so the item that was being merged was often at the very bottom. The
  swimlanes have the same order. `[` and `]` do not reorder Review any more and say why.
  `item list` and `item rank` are as before.
- The Ready, In Progress and Blocked columns of the TUI go by what is dealt with first, too. In
  Progress and Blocked have what is your turn on top, then what has been there longest; Ready has
  what is your turn because its start failed, then what is being started, then the start queue in
  its order, then what is not queued by priority. They went by priority and rank, so an item that
  had just been started could be above one that had been worked on for hours. `[` and `]` still
  reorder the Ready items that are not queued, and say of the others why they do not. `item list`
  and `item rank` are as before.
- `E` edits the active sprint unless you are viewing another one, so it no longer
  needs `V` first.
- `I` opens the Sprint Review of the sprint you are viewing (`V`), once that has
  started, instead of always the active or last closed one. `T` does the same.

- A `sync` without `--watch` runs the Facilitator as well, once.
- `sync --watch` remembers in the database when it last said that a sprint is
  overdue, so restarting it does not repeat that within the hour.
- `sync --watch` reports every change that agents caused since its previous poll,
  not only those it made itself, because the event hook usually gets there first.
  This covers its output, `--json`, `--notify` and `--capture`. A `sync` without
  `--watch` still reports only its own changes.
- `f` follows the agent whose turn it is: the Finalizer while a merge is under
  way, the Reviewer during a review, otherwise the Developer Agent. If that agent
  is not running, `f` goes to its tab, its workspace or the item's worktree, whose
  workspace it reopens if necessary. If nothing is left, it says why, for example
  that the item has not been started or that its worktree went with the merge.
- Accepting an item no longer repeats Definition of Done checks that have passed on
  the commit in its checkout, wherever they ran. With uncommitted changes in the
  checkout, or after a change of the check's command, they run as before.
- In `worktree` mode the Reviewer and the Finalizer do not repeat them either, which saves
  up to two full runs per item. Once every check has passed on the commit under review,
  the brief lists the results and asks the Reviewer to spend its time on the code, the
  acceptance criteria and trying the change out. It may leave those entries out of
  `--dod-json`: they are filled in from the results, marked with `checked_commit`. An entry
  that it reports as unmet stays unmet. The Finalizer goes straight to `item finalize
  finish` if the Base Branch has no new commits, and tests as before if it has.
- In `worktree` mode the task brief and the message about a Rework have the agent run the
  checks once per item instead of twice or more, if the Definition of Done has any: only the
  tests of its changes while it works, then one merge of the Base Branch if a Finalizer is
  set, and `item check` on the last commit. Once that has passed, the agent reports right
  away and does not merge and check again, even if the Base Branch has new commits by then:
  the Finalizer merges and tests the newest ones anyway. A conflict with them only shows at
  the merge. After a failed check, the agent merges once more only if the cause is already
  fixed on the Base Branch, or if the item says that it waits for what another item brings.
  Automatic Review runs only what has not passed on that commit, and asks a Reviewer at once
  if nothing is left. If the agent reports while `item check` still runs, that run counts and
  no second one starts next to it.
- The database moves to schema v27.
- The TUI history shows the result of every check run.
- The TUI details say why Automatic Review needs you directly under the title, and in
  the full details (`Enter`) before the description. Verdicts and other long text no
  longer push it out of the panel.
- The sprint planner and `item refine` ask for acceptance criteria as a Markdown list,
  because the Reviewer judges every list item on its own.
- The TUI footer follows the selected item: `D`, `w`, `v` and `d` in Review, `D`,
  `f` and `p` while it is worked on, `s` in Ready, and the keys for marked items
  while there are any. It shows the keys set under `[keys]`. In a narrow window the
  hints that help least go first; `?` and `q` always stay.
- Long columns in the TUI are easier to move through. A column only scrolls when the
  selected card would leave the screen, up as well as down; it used to keep the card at
  the bottom, so that you never saw what comes next above it. Its lower border says how
  many items are out of sight: `↑ 2  ↓ 13`. A column that you leave with `h` or `l`
  keeps its place, and its item is selected again when you return, or one near it if the
  item has left the column.
- While a form, a dialog or another overlay of the TUI is open, the footer shows its keys
  in place of those of the board, which do nothing then or something else. The burndown,
  the cumulative flow, the swimlanes (`g` changes the grouping), the lists in forms and
  the lists to move an item did not say how to close them. The footer is now the only
  place for these keys, so the overlays no longer have a line of their own for them and
  never cover the footer. It names what Enter does in the field you are in, and the keys
  to scroll only when there is more to see. In a narrow window the key that closes the
  overlay always stays.
- The cumulative flow (`F`) stacks the statuses, from Done at the bottom to Backlog at
  the top, so that it shows the total of each day and where work piles up. Before, it had
  a separate line for each status. The legend now stands beside the chart with the counts
  of the latest day. It used to cover the latest days, or was missing in a small window.
  Each status has a pattern as well as a colour, and a sprint with a single day fills the
  chart instead of showing a few dots.
- The burndown (`B`) has its legend beside the chart, or above it in a narrow window,
  instead of over the lines, with the values on the day of the latest snapshot. The axis
  has whole, round numbers between 0 and the top. The dates start and end with those of
  the sprint and are no longer cut off, and a vertical line marks today. What was recorded
  after the end of an overdue sprint is now shown as well. The lines differ in their marks
  and dashes, not only in colour. What remains is no longer blue, which is Done in the
  cumulative flow.
- The board opens without the Details panel, whose nine rows go to the columns. `i`
  shows it for the selected item and hides it again; its scroll keys only work while
  it is shown. To have it from the start, as before, set `[ui] details = true`. The
  footer calls the key `i Details`, and Enter `⏎ Full details`.
- The TUI header has a line of its own for what an action came to. The board, the
  Product Goal and the sprint moved into its border. The number of marked items
  stays there for as long as there are any.
- An item that is edited while it starts in `worktree` mode is briefed as it is
  when the agent starts, and one that has left Ready by then is not started.
- Task briefs tell the agent to report with that command when it is finished,
  and to run `item block --reason` when it is stuck and `item unblock` once it
  has an answer. Custom briefs can place these steps with
  `{report_instructions}`; they are appended to a brief that omits it.
- The commands in task and review briefs run the build that wrote the brief, as
  the finalizer's already did: by name when `herdr-scrum` leads to it, by its
  full path otherwise.
- `[review] auto_done` without `auto`, for reviews that you start, now accepts an item
  from a Herdr tab instead of inside `item review finish`, which failed when the
  Reviewer's sandbox could not reach Herdr. The output of that command therefore still
  shows the item in Review, without `finalize_started` and `finalize` in `--json`. Work
  that changed after the review is no longer accepted.
- A debug build (`cargo run`) no longer opens the default database, where the
  live board is: opening it migrates the schema, which an older installed
  release may not support. Without `HERDR_PLUGIN_STATE_DIR` it stops with an
  error that shows how to use a temporary directory. Release builds behave as
  before.
- `base_branch` moved from `[finalize]` to the new `[worktree]` section. The old
  place still works; if both are set, `[worktree]` wins.
- In `worktree` mode `item start` is refused if the configured `base_branch` does
  not exist locally, or if none is configured and the main checkout is on a
  detached HEAD. Before, the finalizer was the first to notice.
- `[finalize] merge_args` now shapes the merge that `item finalize finish` makes.
  The finalizer settles conflicts before that, when it merges the Base Branch
  into the item's branch, so options such as `-X theirs` have no effect any more.
- The finalizer's tab opens in the item's worktree instead of the main checkout.
- Reviewers no longer return an item for problems that hardly ever occur. The review brief
  says what is worth a rejection: a criterion or Definition of Done entry that is not met in
  situations that really occur, a defect with real consequences, broken existing behaviour,
  missing evidence, or a dependency on uncommitted changes. Anything smaller goes into the
  note of the approval as a suggestion. With `auto_done` the same bar applies.
- In `worktree` mode with `[finalize] agent` set, Reviewers no longer return an item because
  it conflicts with its Base Branch or is behind it. The review brief says that this is no
  reason to reject: the finalizer merges the Base Branch and resolves conflicts after the
  acceptance. Such a rejection used up one of the `max_rework` rounds for nothing.
- The reviewer's brief names the exact range to inspect,
  `git diff <base>...<branch>`, instead of "the branch point".
- The help (`?`) shows the keys as `[keys]` binds them, and marks an action as `no key` if
  no key sends what it is bound to. It is in two columns in a window of at least 116
  columns, and fits into one of 160 by 45 without scrolling. It also has the keys that it
  lacked: those of the lists of boards and sprints, the swimlanes, the questions, a running
  review or merge, and the refresh in the full details. The key that you bind to `help`
  closes it as well, in place of `?`.
- A list in an overlay stays where it is while the selected entry is on the screen. Before, one
  that is longer than the overlay moved with every step below its first page.
- `[wip_limits] in_progress` counts the items on each machine by itself instead of those of the
  whole board, so what another machine works on no longer keeps the start queue waiting here.
  Items that are not assigned count for this computer. The warning of a move and the status
  line name the other machine that has too many: `WIP over: In Progress mini 3/2`. `review`
  still counts the whole board, and nothing changes for a board whose items are all done
  here. On a board in Chinese, the warning of a move is in Chinese now.
- A plain `item start` (also with `--on`) and `item unblock` warn when the machine they put
  work on goes over `[wip_limits] in_progress`, and still do it. For another machine, items
  dispatched there that have not started count as well, and a batch warns once for each
  machine: `mini has 2 item(s) In Progress or on their way; the WIP limit there is 1`. The
  board shows the warning after `s` and `u` too, in Chinese on a Chinese board. `--queue`
  behaves as before, and an item dispatched to this computer does not warn at `item unblock`
  here, as its main machine keeps the count.
- A machine can be limited to easier items: `max_difficulty = "medium"` in `[machines.NAME]` of the
  main machine's `config.toml` lets it get medium and easy ones only. An item without a difficulty
  counts as medium. The start queue only chooses machines that take the item. To assign a harder one
  to it, in the CLI, on the board or in a plan, or to start one there is refused, with the reason
  and what can be changed. An item in the start queue that its machine, or every machine of the
  board, does not take any more leaves it and is up to you; what is at work goes on. `hub status`,
  `doctor` and the list of `M` show the limit. `item transfer --copy` does not assign the copy to a
  machine that does not take it, also because of `assign = false`, and says so.
- With a `max_difficulty` for the main machine alone, the start queue gives the harder items that
  have no machine to another one that takes them, and the others start there as before. To change
  the difficulty of an item so that it is too hard for its machine gives a warning, in the CLI and on
  the board. If no machine takes an item, the refusal no longer suggests `item start --on NAME`.
- If the config file has a name that is no setting, the board, the warning of a command and
  `doctor` say in which section it is. A setting that has ended up in a section although it
  belongs to the whole file, as after a section that was inserted at the start, is to be moved
  above the first `[...]`, and they say that too.
- When an item is blocked whose agent is on another machine, the notification, the Facilitator's
  reminder and its daily standup name the machine: `S-12 needs you: blocked (on mini) · which key?`.
- An update no longer takes a key away that you have bound under `[keys]`. New actions are `diff`
  (`D`), `rework` (`w`), `retro` (`T`), `toggle_details` (`i`), `your_turn` (`y`), `boards` (`o`),
  `depend` (`a`), `follow_ups` (`O`), `assign` (`M`) and `edit_config` (`,`). If you had another
  action on one of these keys, it keeps that key. The new action has no key then, and the help
  (`?`) says which name to set. The board and `doctor` now warn of everything under `[keys]` that
  has no effect, and why: the name is no action, the value is not a single character, or another
  action has the key. `default_sprint_days` under `[wip_limits.machines]` is to be moved above the
  first `[...]`, instead of being called a wrong name of a machine.

### Removed

- Releases no longer carry prebuilt packages, and `scripts/install.sh`, which
  downloaded them, is gone. Herdr builds the plugin from source, so hardly anyone
  used them, and a release could not be published while GitHub had no free macOS
  machine. Release notes now contain the version's changelog section.

### Fixed

- A copy of a board on another machine shows the same as the main machine for three things that
  only affect what is shown. Its Start Queue shows the choice of the main machine, by the settings
  there, including a machine that the queue chooses only because an item is too hard for the main
  machine; until now the copy showed such an item as waiting for room in In Progress. An
  acceptance that waits in the main machine's Check Queue shows how many runs are ahead on the
  copy as well, with the same card, details, `item show` and `acceptance_ahead`. And after a
  Dispatch is over, a link that the main machine recorded names the machine that has worked on
  the item last, not the main machine. The database moves to schema v73; an older version cannot
  open the new copies and says so.
- On a board in `shared` or `per-item` mode, if the main checkout was already on the branch of
  an item that was started again, the changes kept at `refs/scrum/saved/` stayed there and the
  brief said nothing about the work done so far. The main checkout now counts as the checkout of
  that branch: kept changes are restored into it, and the brief names the commits and changes
  there, without making a worktree of its own.
- A lock file that a killed process left unlocked could be taken for one of a process that was
  killed at the very moment the next process took it over, and a look for killed processes could
  keep the next one from taking it. Looks and takeovers of these files now go through one guard
  file, one after the other.
- A board stopped with `SIGSTOP` did not take its terminal back in raw mode and did not draw
  again after `SIGCONT`, so after its shell had taken the terminal it stayed in the shell's modes.
  On a `SIGCONT` without a `SIGTSTP` waiting it now does as after a `SIGTSTP`.
- A board started from a background shell or with `nohup` has `INT`, `HUP`, `TERM` and `QUIT`
  ignored, and everything that it started inherited this: telling a child to end could not stop
  it. Every process that the board starts now gets the default handlers back, as before only when
  the board itself ignores one of these signals.
- When the quota of the configured Reviewer ran out during an Automatic Review and was renewed
  before the board looked, for example after the computer slept for hours, the review stopped
  without a verdict and waited for the human. The configured Reviewer now reviews the same commit
  once more; if it gives no verdict again, the human decides. The database moves to schema v72.
- Saving an item in `item edit` or the board's editor keeps a description or acceptance criteria
  that has a line `# Description` or `# Acceptance` in any capitalisation. Until now that line was
  lost and the text after it moved to the other field. In the template such a line, and a line
  that starts with `\`, gets a `\` in front, as in Markdown, and saving restores the text as it
  was. See [Your editor](docs/board.md#your-editor).
- Unarchiving an item that was archived in Review after its sprint closed ends its Review visit,
  as closing the sprint does for an item that was still there. Until now the item went back to
  Backlog, but the next time it entered Review the earlier verdict was shown as the current one.
- `item refine KEY --from FILE --apply` accepts the file that `item refine KEY --json` prints as
  it is, also after `--apply`. Until now it found no fields under `refinement` and reported
  success without writing anything. A refinement that proposes nothing now fails with a non-zero
  exit code.
- `backup --out FILE` writes a new file or replaces an existing regular file through a temporary
  file beside it that is renamed at the end, so a full disk or a killed process leaves an earlier
  file of that name as it was. A symbolic link, pipe or device is written through directly, as
  before. See [Backup and restore](docs/commands.md#backup-and-restore).
- The test that guards what a backup restores compares the fields inside
  `item_event.payload_json` one by one, so a new kind of event content fails it until a backup
  keeps it or it is listed in what a restored board leaves out on purpose. The results of checks,
  agent links, prompts and what other machines sent stay left out, as documented.
- The item detail popup (`Enter`) now has every piece of information of the Details panel: the
  dependencies, parent and children, due date, estimate and spent time, Sprint Goal, Definition
  of Ready problems, archive state, operations in progress, and the summaries of the acceptance
  criteria and the Definition of Done. The panel and the popup take them from one ordered list,
  so a new field appears in both, and the panel looks as before.
- If an item was dispatched again to a computer on which `herdr-scrum watch install` had been run
  in two Herdr sessions, an earlier agent in the first session was not closed, and worked on in the
  same worktree next to the new one. It is closed in every session in which an agent of the item
  was started. If such a session does not answer, nothing starts, and the main machine says why.
- On a computer that has joined a board, `item check`, `item block`, `item unblock`, `item steps`
  and `item move KEY review` changed an item that was dispatched to it also if they did not come
  from its agent, although everybody else sees the board of the main machine there. They are
  refused now unless they come from the pane of the agent or its worktree.
- When an item was dispatched again to the same computer, `f` and `item focus` could go to the agent
  of the time before, which was about to be closed, also from the main machine. They say that the
  agent has not started yet, until the new one is there.
- If Herdr listed one agent in the pane of a finalizer and another one with its name, it could take
  until the next sync before the board noticed that the finalizer had stopped.
- `boards leave` and `hub disconnect` could miss an item that arrived and was finished while they
  were cleaning up, and leave its agent, its worktree and its branch behind. They keep messages from
  being handled until they are through, and first wait up to ten seconds for those that are.
- The live connection and the background timer no longer try again what cannot get better: a
  refusal of the hub other than a temporary one, a certificate that is not valid, or an answer
  from something that is not a hub for herdr-scrum. They stop asking and say why and what to do
  in `hub status`; `hub connect`, `hub status` or an update lets them go on.
- When the hub no longer has a shared board, as after its data was cleared, the main machine
  stops trusting the machines it listed before: items in the start queue that wait for another
  machine leave it, become Your Turn and are announced once.
- The main machine finishes a copy of a board that it has begun to upload to the hub before it
  makes a newer one, and sends only the parts that the hub still lacks. A slow connection
  completes a copy even while the board changes all the time.
- A base branch whose commits for a machine are larger than the 64 MB that one file on the hub
  may be is not sent. Instead of a refusal without advice, `hub status` on the main machine
  says to fetch the commits on that machine with Git and run `boards join` there again.
- The database moves to schema v70.
- If `item finalize finish` was interrupted after it had merged an item and removed its worktree,
  accepting the item again moved it to Done, but its branch stayed and the merge was missing in the
  history of the item. Now the branch is deleted and the merge recorded, and the finalizer is told
  that there is nothing left to merge or to test, also if you have unlinked the item. Running
  `finish` again in the same place did all of that before, but left the workspace of the item open;
  it closes now.
- After such an interruption, `item finalize finish` removed any other worktree that was on the
  branch of the item by then, with the files in it that Git ignores and without a warning. It also
  removed one of another branch in the directory where the worktree of the item had been. Both stay
  now, and a warning names them.
- An item could get to Done without its merge, with its branch left behind: if `item finalize
  finish` was killed in the middle of the merge and you accepted the item again, and also if its
  worktree was gone for another reason or Herdr did not answer. As long as the branch of the item
  has commits that the Base Branch lacks, it stays in Review now. The refusal and the Done dialog
  give the command that brings the worktree back. `item move ... done --force` still skips the
  merge, and items without new commits are accepted as before.
- If the work of an item is in its Base Branch already and its worktree is gone, accepting it does
  not ask for the worktree any more when checks of the Definition of Done have not passed on the
  last commit. It skips them with a warning. The Finalizer of such an item opens its tab in the
  workspace of the repository, and not in that of another checkout that is on the branch by then.
- Backups have the burndowns of all sprints and remember which sprint an item has joined or left.
  Until now, `report burndown`, the burndown on the board and the data for a Retrospective were
  empty for every sprint of a restored board, also if it came from the last backup that
  `boards delete` writes, and closing a sprint that was active in the backup recorded no change of
  its scope. Older backups can still be restored, without what they lack. [Backup and
  restore](docs/commands.md#backup-and-restore) lists what a restored board does without.
- A backup shows the board at one moment. If another process added an item and a dependency while
  it was being written, it could have the dependency without the item, and `restore` refused the
  whole file.
- An automatic backup only gets its name once it is complete and on the disk. Until now, a full
  disk or a killed process could leave half a file, which counted as the newest backup: the next
  one was only written after `interval_hours`, and it took the place of a good one among the
  `keep` newest.
- The sprints of a restored board are in their old order again. They were the other way round, so
  that lists began with the oldest sprint, and the forecast went by the oldest ones instead of the
  latest.
- Archiving several marked items on the board no longer stops at the first item that is refused,
  for example because it has been dispatched to another machine. The other items are archived,
  the board refreshes, and the marks of the archived items are cleared. When one item stayed, the
  status line says which and why, such as `S-2 dispatched to mini`; when several stayed, it lists
  only their keys, such as `failed: S-2, S-4`, before the count and any hint that a tab stays
  open in another Herdr session, so they fit an 80-column window. If clearing the link of an
  archived item fails, the CLI and the board say so instead of keeping silent; the item stays
  archived. Pressing `A` again does not restore the items that were just archived. The board and
  `item archive` / `item unarchive` now share one path for releasing tabs, clearing links and
  refreshing badges.
- Accepting a sprint plan, in the board's planner and in `plan`, writes the sprint and its items,
  its Sprint Goal items and the link to the requirements document in one transaction. If a
  Sprint Goal item or the document cannot be recorded, nothing stays behind: no sprint, no new
  item, no goal mark, and a requirements document just written is removed again, together with
  the `docs/requirements` directory (and `docs`) if the plan created them. The board and
  `plan` share this path, and the JSON output of `plan` is unchanged. An error that the board
  used to overwrite with `started ...` is now shown in the planner.
- Saving an item in your editor no longer undoes what others have changed in the meantime. Only
  the fields that you have changed are saved, so the points that an agent sets while you write a
  title stay. Until now all fields went back to what they were when the editor opened, and the
  history only said `fields updated`. If a field that you have changed has got another value on the
  board as well, nothing is saved: the message names the field, your text is kept, and the next
  edit goes on from it, so that you can decide. `item edit` with flags only writes the fields that
  they name.
- `item refine` keeps what has changed on the board while the planner was at work or the question
  was open, such as the title and the priority; split items get the new priority and labels. If the
  acceptance criteria, the points or the difficulty have changed in that time and the proposal
  would replace them, it is refused and says so. The item and its split items are written together
  or not at all, so after a failure none of them are left over, and the next try creates none twice.
- `boards join` used to accept a board whose slug the hub reported with anything but what
  herdr-scrum makes (lowercase letters, digits and single hyphens in between). It stored that
  text and wrote it into the commands that agents run. The join is now refused with the slug
  named, and nothing of the board is left on this computer. Boards already in the database work
  as before.
- `restore` and `restore --dry-run` now refuse an `--as-slug` that is not a slug of that shape,
  and a backup whose item keys are not `S-` followed by digits, naming the value and writing
  nothing. Item keys follow the same rule as dispatch messages. Backups and boards of the usual
  shape restore and join as before.
- An item key that a database already had and that is not `S-` followed by digits is now quoted
  where herdr-scrum writes it into the command of a Herdr tab (`item check`, `item review
  continue` and the other long steps), so it cannot add arguments or another command.
- The skill's `scripts/scrum.sh` now finds `herdr-scrum` in an installed Herdr plugin
  (`~/.config/herdr/plugins/github-installations/<plugin>/<install>/checkout/target/release/herdr-scrum`)
  when it is not on `PATH`, and it no longer runs `./target/release/herdr-scrum` from the current
  directory, which could be another repository or an older build.
- Scope changes at sprint close are now counted by local date instead of the UTC date of the
  event: an item added on the evening of the first day no longer counts as a change west of
  UTC, and one added early on the second day no longer slips through east of UTC. Removals
  follow the same rule. Sprints that are already closed keep the numbers recorded when they
  closed.
- The WIP limit `[wip_limits] in_progress` is counted the same way everywhere now: the items
  In Progress on a machine, plus those that will be in a moment. On this computer those are the
  items whose agent the start queue is starting; on another machine, the items dispatched there
  that have not started yet. So `item move`, a Rework, a plain `item start`, `item unblock`, the
  status line of the board and the start queue give the same answer. The warning says that items
  not started are included only when there are some: `mini has 3 item(s) In Progress or on their
  way; the WIP limit there is 2`, or `In Progress has 2 item(s), including those still starting;
  the WIP limit is 1`. The limit for Review and when the start queue starts an item do not
  change.
- When the hub had been down for a while and came back, the board showed every machine as
  offline on its cards and in the status line for all that time, until the machines reported
  again. The board now waits until this computer has seen a machine offline for two minutes
  before it says so there; a machine that reports within those two minutes never shows as
  offline. A machine that stays offline shows as before, with the time since the hub last heard
  from it. `hub status` and the list of `M` still show what the hub says.
- When the short grace period after a Reviewer, a Finalizer or an agent began to run out, the
  board could miss the stop if it ended while the event hook was at work: the hook judged it
  once more before the end and worked out how long to wait afterwards, and then it expected no
  event any more. The reminder that a Reviewer ended without a verdict, that a Finalizer waits
  for you, or the move of an item to Review with its agent then waited for the next sync. The
  board now judges and waits from the same moment and looks again at once when the grace has
  ended in between.
- On a shared board, an item that nobody has assigned to a machine has the name of the main machine
  once it goes to In Progress there, so that you see who has done it: on the card, in the details,
  in `item show`, `item list --machine` and `--json`, also in Review and Done and on your other
  computers. That goes for a start, the start queue, a move by hand and an item that is opened
  again. The history says `started on next-m6`, or that the queue chose it. Until now only assigned
  items and those of other machines had a name. An item whose agent does not start has none. Back
  in Ready, the item starts on the main machine again, unless you cancel that with
  `--clear-machine` or `--anywhere`. It counts as assigned only once you assign it yourself. Without
  a hub, and on a board that is not shared, nothing changes. Earlier items stay as they are.
- When the file that came with a message from another machine arrived damaged, it was downloaded
  again every minute until the message was 30 days old, which for a file of 64 MB could be tens
  of gigabytes a day. It is now tried again after 1 minute, then with a pause that doubles each
  time, up to 1 hour; a file that is whole again is handled as usual, and a restart goes on with
  the pause that was set. Other failures keep their pauses.
- When an untracked file name with a line break stopped a Base Branch from following, `hub status`
  and `hub follow` printed the reason over several lines. Both now show it on one line, as
  `--json` does, with the file name written the same way; spaces within a name stay as they are.
  An error that `hub follow` reports is on one line too.
- What the board does in the background is now done to the end, also if the Herdr tab closes in
  which it has begun. Herdr then ends everything that belongs to the tab, and that included the
  board's own work: a checkout in which an item was prepared ahead was deleted only in part, and
  gigabytes stayed. The same could happen to what a board or a command in a tab had begun for
  other machines: a Rework, which was then up to you, a message to an agent, the saved progress
  of an item, a Base Branch that follows, or the removal of what a finished item has left.
- Checkouts that were not deleted to the end (`*-ahead-<number>.removed`) are deleted by the next
  sync, also those that an earlier version has left.
- The board of another machine says how the agents are that work on its main machine, as that one
  does: `working`, `checking`, `queued`, `idle` or waiting for you, on the card, in the details and
  in `standup`. The light on the progress bar moves for them as well. Until now, only the agents
  on other machines had a state there. Nothing is left of an agent that has exited or was unlinked,
  or of one whose Herdr does not run. An agent that stops and goes on all the time sends a copy
  every ten seconds at most. Checks that wait for their turn on the main machine are shown there
  as waiting, with their place in the queue, and no longer as `checking`. This needs the new
  version on both computers. The database moves to schema v68.
- `boards leave` and `hub disconnect` no longer leave an old agent at work on an item that was
  taken back while Herdr did not answer on that computer. They try once more to stop it first, and
  go on if that works. If one agent cannot be stopped, they leave the connection, the board and all
  items as they are, and say which item it is, why its agent could not be stopped and what you can
  do. `boards leave` only looks at the board that you leave. `hub disconnect --force` still
  disconnects in any case, and its warning about an agent that may still be at work now names the
  board as well.
- `boards leave` and `hub disconnect` now also clean up items that are Done or cancelled at their
  main machine before they leave, when the background cleanup has not done so yet: they stop the
  agent, remove the worktree and delete the branch, and tell you where a worktree with uncommitted
  changes or a branch with unreported commits stays. If an agent cannot be stopped, or another
  `hub clean-up` is still running for such an item, they are refused and leave the connection, the
  board and all items as they are, naming each item and why; run them again once Herdr answers or
  the cleanup has finished. `boards leave` only looks at the board that you leave.
  `hub disconnect --force` still disconnects, cleans up what it can, and warns about each item
  whose agent may still be at work and where its worktree and branch stay.
- With `[finalize] prepare_ahead = true`, when the Finalizer of the first item stopped without
  a result or waited for you, the history of the next item said `main has new commits` even
  though the first item was simply not merged. It now says which item was not merged, as in
  `S-1 was not merged`. `main has new commits` is only written when the Base Branch really got
  other commits than the first item brought.
- A reason why a Base Branch did not follow becomes one line only at line breaks and the
  whitespace around them, so a `git -C` command in it keeps a path with two spaces in a row.
  The reason that a joined machine shows for its own branch in `hub status` is on one line
  too, also in `--json`. Leaving out temporary directory names (`tmp_objdir-scrum-*`) gives
  the same result when done more than once.
- On Linux, a change that was not committed yet could be left out when an item went on from
  earlier work, on another machine for example: the file was as long as before and was written in
  the same second in which Git had last noted it. The next agent then went on without that
  change. Now such changes are always taken along.
- In `worktree` mode, and for items that another machine works on, every item now has one
  workspace in Herdr on a computer, from its start to its merge, grouped with that of the
  repository. Its agent, the arrival of its commits, the checks, the Reviewer and the Finalizer are
  tabs in it. Until now each step could open a workspace and close it again, and the tabs of several
  items came together in `<board name> · scrum`. When a step has ended and nothing else is open
  there, a tab named `shell` keeps the workspace open for the next one.
- If you have a workspace open in the repository, items with a worktree no longer open another one
  for it. If you have several, they use the one in which you run the command or have the board open,
  and otherwise the oldest. If there is none, also because the repository is open only in a later
  tab of a workspace that began somewhere else, the board opens `<board name> · scrum` once, and the
  next sync closes it when no worktree is open any more, unless you use it. Before, Herdr opened one
  with the name of the repository as well, and that stayed.
- The shared workspace of a board is always opened in the repository. The Finalizer or the checks
  could open it in the worktree of an item, and the tabs of other items then came in there. A
  shared workspace that an older version has left in a worktree is not used any more, even if the
  worktree is gone by now: the board opens another one in the repository. Close the old one when
  nothing in it is running.
- Cancelling an item in `worktree` mode closes its workspace. The worktree stays, and so does a
  workspace in which you have opened a tab of your own.
- `item show` and `item show --json` now say how many runs come first while an item waits in
  the Check Queue to be accepted, also when it has no pending Check Round: `dod checks: queued
  to be checked (2 ahead)` and `acceptance_ahead` (`null` when it does not wait), as the card
  and the details already showed.
- With `[dod] max_running` of 2 or more, a run that waits for a checkout directory that
  another run uses no longer takes a place in the Check Queue: runs in other directories can
  go on before it, items that share a checkout still take turns on it, and the order is
  otherwise first come, first served. `worktree` mode, a limit of 1 and no limit work as
  before.
- Ending the board with `kill PID` (SIGTERM) now restores the terminal and tidies up like `q`:
  helpers and the pane are let go, and an open editor is told to end, so what it wrote is saved
  or kept. What you typed into a built-in form is kept as a draft under `unsaved/` and restored
  when the form opens again, also when the board ends with `q`, `Ctrl-C` or a lost terminal;
  submitting or discarding the form removes it. Before, the signal killed it at once, without
  restoring the terminal. When the board is stopped with SIGTSTP, it gives the terminal back to
  the shell first, and when it comes back with `fg` (SIGCONT) it enters raw mode and its screen
  again, redraws and uses the current terminal size; before, keys needed Enter and the screen
  stayed as it was. A SIGCONT that comes before it has stopped, as from a script that sends both
  signals one right after the other, is not lost either: the board then goes on without stopping.
  In a pane without a shell, where the system stops no process, the board waits for the SIGCONT by
  itself, and ends when the pane is closed.
- An item in Review whose agent is Waiting for Approval now shows as Blocked wherever its
  status is printed, as on the board: in the unfinished items and feedback of `sprint
  review`, the action items of `retro write`, the JSON of `export` (with the agent in
  `waiting`), the messages of `item move`, `item rework`, `item start`, taking back and
  other Machines, and the confirmations before archiving or returning to the Product
  Backlog. Before, some of them still said Review.
- The warning of `item archive` now says `blocked` for an item that waits in Review, as the
  board shows it, instead of `review`. `item refine --apply --json` and the `reused` items of
  `plan --json` print the item as `item show --json` does, with `status` `blocked` and the
  waiting agent in `waiting`.
- A backup written while an agent was Waiting for Approval in Review no longer leaves an
  open blocked period after restore. `report impediments` showed one that never ended,
  because the history had the beginning of the wait without its end. Restore now ends a
  wait that the backup left open, and backups from older versions still restore.
- A reason why a Base Branch did not follow is shown on one line in `hub status`, its
  `--json` and the list of `M` on the board, even when a Git error has several lines.
  Temporary directory names that change from one attempt to the next are left out of the
  reason, so the same failure sends `has` again only when it changes.
- Automatic Review now warns that uncommitted changes are gone when it creates a deleted
  worktree again before starting a Reviewer, also on a board without Definition of Done
  check commands.
- On a board that another machine shares, `f` and `item focus` now jump to the agent of an item
  that this computer received; if its agent has exited, they try its tab, workspace and worktree
  as on the main machine. For an item worked on by the main machine or a third machine, including
  one in review or merge, they ask that machine to show the agent instead of using the Herdr ids
  recorded in the copy, which may mean another pane, tab or workspace here.
- The board quits by itself when its terminal is gone, for example because the window was closed
  or SSH lost the connection. If the system did not tell it with a signal, it stayed and kept a
  processor core busy until somebody killed it. If the system did, it died at once, without
  tidying up. Now both end like `q`, within seconds. An open editor is told to end as well, and
  what it has written is saved or kept for the next edit. The planner no longer goes on after
  the board has ended, also after `q`.
- An agent that runs `item check` and had to get approval for it no longer leaves the badges
  of its pane and workspace at `blocked`. The item was In Progress again, but the next sync
  found nothing to change and left the badges as they were; the command now refreshes them
  when it records the change.
- On the copy of a board at another machine, `item show` no longer prints `progress:
  nothing saved so far` for an item that was dispatched to another machine and has started
  there. The copy does not have the Saved Progress of its Main Machine, so the line is left
  out there, as the details already did.
- On a board without `[finalize] agent`, a queued item no longer starts while the branch of an
  item that it depends on is Done but not merged. It started without that work, and nothing said
  so. Now it stays in the Start Queue, and `item show`, the details and the dialog say which branch
  has to be merged where, such as `queued to start · waits for the merge of scrum/demo/s-1 (S-1)
  into main`; the card says `once S-1 is merged`. It starts by itself with the next sync after the
  merge, also for another Machine. In `--json`, `queued_start` has `waits_for_merge` during that
  time. After a squash or a cherry-pick, which Git cannot tell from a missing merge, `item start
  KEY` starts the item. A plain `item start` never waits for a merge, and now reminds you once if
  one is missing. Where a Finalizer merges, nothing changes.
- When `git update-ref` is given up while it holds the lock of a Base Branch on a very busy
  computer, it no longer leaves `refs/heads/<branch>.lock` behind. That lock kept the branch
  from following until somebody removed it by hand. Git now gets the time it needs to remove
  its locks after it was told to end, before it is killed; if it still has to be killed, its
  lock on the branch is removed.
- If `git update-ref` still has to be killed while it updates a Base Branch, the `HEAD.lock` it
  left and, in a repository that uses reftable references, `reftable/tables.list.lock` are
  removed as well when Git confirmed that this update holds them. They also kept the checkout
  and the branch locked until somebody removed them by hand. Locks of another process stay.
- An agent that runs `item check` in the background and ends its turn until the checks are
  through no longer counts as stopped. The item went to Review as having no Completion Report
  and became your turn, and the Start Queue started another item in its place, until the agent
  went on some minutes later. Now it stays In Progress, and the card, the details and `standup`
  say `checking`. Once the checks have ended, or their process was killed, the agent has a minute
  to go on. An agent that exits meanwhile is still noticed at once, and one that is Waiting for
  Approval is still Blocked. A machine that works on an item for another one does not report such
  an agent as stopped either; the main machine needs no update for that.
- A Finalizer that runs its tests in the background and ends its turn until they are through no
  longer counts as stopped. It became your turn, and the merge queue went on with the next item,
  so that one of the two had to be merged and tested again. Now the merge keeps its place while
  the tests run, and the Finalizer has a minute to go on once they have ended or were killed. For
  that, its brief has it run each test with the new `item finalize test KEY --token T --
  COMMAND`; a running `item check` of the item counts as well. A Finalizer that is Waiting for
  Approval or has exited still gives up its place at once. What a test leaves running, such as a
  server, does not count, nor does a test after an hour. The database moves to schema v63. If
  your agent may only run certain commands, allow it this one.
- The same goes for a Reviewer: Automatic Review stopped without a verdict and it became your
  turn, although the Reviewer only waited for its tests. Its brief now has it run each test with
  the new `item review test KEY --token T -- COMMAND`, and the review goes on with the same rules
  as a merge. The database moves to schema v67. If your Reviewer may only run certain commands,
  allow it this one.
- The same goes for the agent that works on an item and waits for a command of its own in the
  background, such as a long measurement. The item went to Review as having no Completion Report
  and became your turn, although the agent went on and reported later. Its brief now has it run
  such a command with the new `item test KEY -- COMMAND`. The item then stays In Progress, and the
  board says that the agent is `working`, until a minute after the command has ended or was killed,
  and for an hour at most. This also counts on the main machine if the agent is on another one. The
  command runs in any case, with its own output and exit code. The database moves to schema v69. If
  your agent may only run certain commands, allow it this one.
- `plan`, including the board's sprint planner preview, warns like `item edit` when it changes
  the difficulty of a reused item so that it is too hard for the machine that it is assigned
  to. The plan is still saved. The warning is in the preview, on stderr, and in `warnings` of
  `--json`.
- The Base Branch of a board from another Machine follows also with Git 2.30 to 2.33, such as
  that of Debian 11. These versions keep an answer to themselves for which `hub follow` waited
  forever. The branch stayed where it was, no later commit arrived either, nothing said why,
  and Git left the branch locked for as long. Now it is as safe with them as with a newer Git:
  nobody can move the branch while the files are written.
- If Git does not answer for 10 seconds while the Base Branch is locked, that attempt is given
  up and nothing stays locked. `hub follow` and `hub status` say so, and it is tried again a
  minute later.
- When Git fails to say that it has moved the Base Branch, the old files are put back only if the
  branch is still where it was. If you had committed on top of the new commits in the meantime,
  they were put back as well, looked like changes of yours, and the branch did not follow any
  more. If the branch is anywhere else, the files stay as they are, and the error says where it
  is and which commit they are from.
- `hub status` says when a process has been at the Base Branch for more than 3 minutes, and how to
  end it: until then, nothing new follows. `hub follow` does so at once in that case. It said
  `nothing new` after waiting for a minute.
- If `hub follow` is killed while it writes new files, or the computer goes off, the next attempt
  puts back what was written and then follows. Until now these files were taken for changes of
  yours, and the branch did not follow any more. Files that you have changed since then stay as they
  are, and the reason names them. Nothing old is written if you have moved the branch in the
  meantime, and locks that a killed Git has left are removed.
- A file that you have deleted or emptied after `hub follow` was interrupted is not put back any
  more. Git removes a file before it writes the new one, so that looked the same, and your deletion
  was undone. Now a missing or empty file comes back only if that certainly happened before the
  interruption. Otherwise it stays as it is, and the reason names it.
- No lock has to be removed by hand any more if the computer goes off, or Git is killed, in the
  moment in which it locks the Base Branch. What it is about to lock is written down before, in
  `scrum-follow-locks` in the Git directory, and the next attempt removes what is left. A Git that
  was given up before it confirmed its locks also gets the time to remove them before it is killed.
- When Git fails to move the Base Branch, it locks the branch again while the old files are put
  back. Another Git process could move the branch in that moment, and the old files ended up on the
  new commit as changes. If that lock takes longer than 2 seconds, the files are put back without it.
- If the disk has too little room for the new files of a Base Branch, no file in the checkout
  changes, and the reason says which disk it is and how much is needed. Until now Git began to write
  them, failed in the middle, and everything was put back, again every minute.
- The `git stash` command that `hub follow` suggests for files that could not be put back now also
  works when one of them is already deleted in the index, as after a failed index restore, and with
  spaces in their names. It resets the index of those paths first.
- If `hub follow` fails while the branch is at another commit, only files that still hold what Git
  wrote go into the half-written note. Files that you changed in the meantime no longer count as
  not changes of yours, are not named with the command that stashes them, and stay as changes of
  your own.
- The next attempt to follow removes temporary directories `tmp_objdir-scrum-*` in `.git/objects`
  that killed attempts have left and that no process uses any more, instead of waiting for
  `git gc` and losing the space of large Git LFS files. A directory without a lock is removed
  only once it is a day old, so one that an older version is still using or a process has just
  made before locking it stays. Directories in use and everything else stay.
- Once the branch has followed, the notes `scrum-half-written-*` and `scrum-interrupted-*` in the
  Git directories of its checkouts for other commits are removed. One for the commit that the
  branch is at stays while its files still differ.
- With Git 2.30, the Base Branch stays as it is while a locked worktree that is on it is not
  there, for example because its drive is not connected. That needed Git 2.31.
- Several commands or tabs at the same moment no longer take one that has just begun for one
  that was killed. On a busy computer, `item start --queue` then failed with `the start of S-4
  was cancelled while its agent started`, and the item left the Start Queue as interrupted. The
  same could happen to a merge, to a step of Automatic Review, and to a Completion Report or a
  Rework that arrives from another Machine.
- An item that arrives from the Main Machine together with new commits of the Base Branch starts
  also if this computer is busy. Its start and `hub follow` could be in each other's way, and one
  of them failed with `cannot lock ref 'refs/remotes/hub/main'`. They take turns now.
- With `[ui] locale = "zh"`, the board's own warnings after a move, a Rework, an
  acceptance or unblocking are in Chinese too: uncommitted work in the worktree, the
  Definition of Ready and Definition of Done, Automatic Review, notifications, the Merge
  Queue, the Start Queue and handing an item back to its agent. Paths, commands and
  errors from elsewhere stay as they are; the CLI and `--json` keep their English text.
- The board's own warnings when an agent starts, when an item is dispatched to another
  machine or when work from another machine is taken in are in Chinese with
  `[ui] locale = "zh"` too: falling back from worktree mode, files not copied during
  preparation, other work kept on this computer, a branch that was rewritten, the Hub
  not having the Dispatch yet, nothing listening for the answer or the Hub, and failures
  in `sync` and `review finish`. Text quoted from Git, Herdr, the Hub or the system stays
  as it is; the CLI and `--json` keep their English text.
- The wheel no longer leaves the column. Fingers on a trackpad never move quite straight, and
  what went sideways changed the column, like `h` and `l`. The wheel now scrolls the column
  under the pointer instead of the current one, or the Details panel, and stops at the ends;
  scrolling sideways does nothing. One notch moves the selection by about one card instead of
  several. A scroll belongs to the place where it began, also if the pointer moves on or an
  overlay opens before it is over. It works while you type a filter as well.
- In overlays, the wheel scrolls any text by one line at a time and stops at the ends of a
  list. In forms it changed the type, the priority or the way a sprint starts, and went to
  another field; now it does nothing there. It also leaves the result of the last action and
  the question whether to discard what you entered on the screen.
- On macOS, the board no longer freezes now and then while an agent starts. It showed nothing
  new and took no key until the agent had started, for up to 90 seconds, because a command
  that the board ran at the same moment did not seem to end before.
- The board is no longer drawn again for every move of the pointer.
- On Linux, a key right after a long scroll or many moves of the pointer works at once. The
  board could leave it unread until the next key.
- A command whose output is cut off, as with `herdr-scrum doctor | head -1`, no longer crashes
  with `failed printing to stdout: Broken pipe` and exit status 101. It prints nothing more,
  but finishes its work, and its exit status only tells whether that was done. Before, an
  `item finalize finish` that nobody read merged the item, but left its workspace open and did
  not start the next merge. `sync --watch` ends as soon as its reader is gone, also while
  nothing happens on the board. If the output cannot be written for another reason, such as a
  full disk, the command also finishes its work first, and then reports an error and fails.
- `item refine` asks on stderr whether to apply the proposal, so you see the question and can
  answer it when the output goes to `head` or `tee`. The question went into the pipe, and the
  command waited for an answer. It asks only if stdin and stderr are both a terminal, like
  `boards delete`.
- Items that are started at the same time no longer fail now and then with `failed to read
  .git/worktrees/.../commondir`. Git can stumble over a worktree that another start has only
  half created, so one worktree of a repository is created at a time, also by different
  processes. A start waits for the others, for ten minutes at most. So does the removal of a
  worktree after a merge, for 100 seconds at most.
- The end of a merge no longer closes the workspace of the board together with every tab in
  it. That happened if the Finalizer was the first to need that workspace, because the one of
  the item had been closed: Herdr then takes it for the workspace of the item's worktree.
- `item review cancel` on an item that you accepted and that waits in the merge queue says
  so, and that `item finalize cancel` takes it out of the queue. It said `has no pending
  review`, which did not help. The item keeps its place, as before. For an item that
  `auto_done` accepted the command still works.
- Long lines of the help are no longer cut off, such as the one for `d`.
- A filter (`/`) selects what it finds, also in another column, so that Enter opens it. The
  selection used to stay in its column, where nothing was selected if nothing matched. An
  item that still matches stays selected; `/` jumped to the first one in the column, even
  if you typed nothing.
- A filter that is the key of an item in the view, such as `S-3`, selects that item. Another
  one was often selected, and opened by Enter, because it mentions S-3 or because its key
  has that text in it, as S-30 does. The filter still shows all of them.
- While you type a filter, the footer shows how to clear it and how to end the input. It
  showed the keys of the board, which were typed into the filter.
- The Product Backlog item for feedback of several lines from a Sprint Review has the
  first line as its title. It could take the first 97 characters with their line breaks.
- Repositories with the same folder name no longer share a board. Boards were only told
  apart by that name, so the items of `client-a/api` and `client-b/api` were mixed, and
  agents started in the repository that had come first. Now the path counts: the second
  repository gets the board `api-2`. Existing boards keep their slugs, so `--board`,
  `default_board` and `[boards.<slug>]` work as before. If two of your repositories
  shared a board, it stays with the one whose path it has (`herdr-scrum boards`); in the
  other, create an item to get its new board and move its items there with
  `herdr-scrum --board api item transfer S-1 --to-board api-2`.
- Folders whose names are all Chinese no longer share the board `default`. Each has its
  own, `default-2` and so on, and the board shows the name of the folder.
- The board of a repository that you moved follows it even if its slug is not the folder
  name, and its agents start in the new place. Before, the old path stayed on the board,
  so no item could be started. One line says that the board has followed. That goes for
  a board that you select with `--board` or `default_board` as well. Only a folder with
  exactly the same name counts: `foo-bar` no longer gets the board of `foo.bar`.
- `item list`, `sprint current`, `standup` and all other commands that only read no longer
  create a board in a directory without one, nor the database before its first use.
  Neither do dry runs.
- Automatic backups of a board no longer delete those of another one whose slug starts
  the same, such as `api` and `api-client`, or take them for its own and skip a backup.
- What you write in your editor is no longer lost when it cannot be saved. If a field is
  wrong, the title is empty, the database refuses the item or the editor exits with an
  error, `item edit` and `e` in the TUI keep the text. They say which fields are wrong
  and where the text is, and the next edit of the item goes on from it, with the reason
  above the text. Until then the details of the item show the reason and where it is.
  Emptying the file discards it. `retro write --draft` keeps your notes in the same way,
  also when you answer no, and then does not ask the planner again. In the forms of the
  TUI and its Retrospective, the text stays there if the editor fails.
- `item edit` without flags and `e` no longer drop a line above `# Description` that is no
  field, such as a misspelled name or a description without its heading. They say so
  instead of saving the item without it.
- An item can only be open in one editor at a time. The second one used to overwrite what
  the first one had saved.
- `$VISUAL` or `$EDITOR` counts as not set if it is empty. The text itself used to be run
  as a command.
- Sending a message with `p` in the TUI no longer stops the board until Herdr answers,
  which can take up to 90 seconds. The form closes at once and the card says
  `messaging…`; until the message has arrived, other actions such as a second message, a
  review or accepting the item are refused. If it does not arrive, the board says why, and
  `p` brings the text back to change it and send it again.
- When `item prompt` or `p` cannot deliver a message, the error gives Herdr's reason. The
  CLI put the whole message in front of it, and the TUI left it out.
- Text pasted into the TUI no longer acts as key presses. The first line break used to
  submit the form, for example sending half a message to the agent, and the rest ran as
  shortcuts. Now the whole text goes into the current input, and without one nothing
  happens. Inputs that can hold several lines keep the line breaks, one-line inputs turn
  them into blanks, and number fields only take the digits.
- The forms for a message to an agent, a block reason and an unblock note grow with their
  text and wrap it, and so does the input of the sprint planner. They used to cut off what
  did not fit into one line. The planner's conversation shows line breaks.
- A refresh of the TUI no longer moves the selection to another item, or a scrolled
  column to other cards, when items above them come, go or change places.
- The TUI filter ignores blanks at its start and end.
- An agent that has a question of its own at its start, as Codex does the first time it
  runs in a repository, no longer gets its brief typed into that question, where the
  Enter after it could have answered for you. Whether Herdr notices the question at once
  or a moment later, the outcome is now the same for a Reviewer, a Developer Agent and a
  Finalizer: the notification, the card and the details say in one sentence which agent
  waits, in which repository and what to do. Its tab stays open, `f` leads there, and
  once you have answered, the usual key starts it again and closes that tab. Automatic
  Review used to stop with a long command as the reason, or to wait for ten minutes.
- A brief that could not be delivered no longer ends up in the item's history and in the
  notification, together with the token of the Reviewer or Finalizer.
- When Automatic Review could not start a Reviewer and you then started a review
  yourself, the card no longer goes on saying that Automatic Review needs you.
- Writing the Sprint Review with `w` in the TUI now records that it was held, so
  the Facilitator stops reminding you, and no longer replaces an existing document
  without asking.
- `item new` and `item edit` take values for `--desc` and `--accept` that start with
  `-`, such as a list. They used to fail with `unexpected argument`.
- The details panel of the TUI scrolls to its last line, even when long text wraps.
- The details panel of the TUI keeps the line breaks and the indentation of the
  description, which used to run together into one paragraph. There and in the full
  details (`Enter`), long lines of the description, the Completion Report and the
  finalizer's note are aligned when they wrap, in Chinese too.
- The full details (`Enter`) show how the merge of an item stands, with the finalizer's
  note. The note of a successful merge was only in the panel. The note of a failed one is
  no longer repeated in the history below it.
- `sprint review` no longer counts as held when it only prints the review
  (`--print`) or finds a document there already.
- The English footer of the TUI is no longer cut off between 110 and 121 columns.
- In a window of 80 columns, the form to start an agent and the Retrospective say again
  how to close them. In the Sprint Review and the standup, a message such as `wrote ...`
  no longer takes the place of the keys.
- The form to link an item (`L`) shows the field for the agent, which was cut off.
- `Esc` in a form no longer discards what you entered without asking. If you changed
  something, the first `Esc` keeps the form and says so, the second one closes it, and
  any other key goes on with the form. That also holds for the feedback in the Sprint
  Review and for the message in the sprint planner, which is discarded then; the
  conversation is kept as before. The footer shows `Esc Esc Discard` while there is
  something to lose. A form without changes still closes right away.
- `Esc` on a filtered board clears the filter instead of quitting. With marks as well it
  clears those first, and the filter with the next press. The footer says so. The
  selected item stays selected, now also when you clear the filter with `c`.
- `f` without a selected item no longer claims that the item has no agent.
- The Base Branch only gets work that passed its tests. The finalizer used to
  merge in the main checkout and test afterwards, so a failure left the merge on
  the Base Branch. Now it merges the Base Branch into the item's branch in the
  item's worktree and tests there; `item finalize finish` then merges exactly
  that into the Base Branch. If the Base Branch has moved in the meantime, for
  example because another item was accepted, `finish` changes nothing and asks
  for another merge and test.
- Accepting an item no longer switches the branch of the main checkout. Its files
  only change when it is on the Base Branch, by a fast-forward. If that would
  overwrite uncommitted or ignored files, nothing moves and the item stays in
  Review with the reason.
- Accepting an item deletes its local branch once the branch is merged and the
  worktree removed, whatever the main checkout is on. Branches used to pile up, and
  an item that was reopened went on from its old one, behind the Base Branch. A
  branch that got another commit since its tests, or that is checked out in another
  worktree, stays and causes only a warning. An item that gets to Done without a
  merge keeps its branch. Branches of items accepted earlier stay as well;
  `git branch --merged main --list 'scrum/*'` lists them.
- An item whose branch is also checked out in another worktree can be accepted. The
  finalize failed after the merge had been prepared.
- Accepting an item no longer merges commits that are not its own. Worktrees were
  cut from whatever the main checkout was on, but merged into `base_branch`. Now
  a start settles the Base Branch (the board's `base_branch`, the global one, then
  the main checkout's current branch), cuts the worktree from it and records it
  on the item; the finalizer merges back into the recorded branch, even if the
  configuration has changed since. `item start`, `item show` and the TUI details
  show it, and backups carry it. The database moves to schema v21.
- New files that nobody has committed are noticed even if Git is set to hide them
  (`status.showUntrackedFiles = no`). Accepting an item merged its branch without them
  and then deleted them together with the worktree. Now the item stays in Review with the
  reason, and in `worktree` mode a move to Review warns about them.
- `[worktree] setup` and the Definition of Done checks find the programs that your shell
  finds when they run from a board in Herdr, or from the plugin's hooks. They had the
  `PATH` of the Herdr server, so `pnpm install` failed with `command not found` if nvm,
  bun or Homebrew provides `pnpm`, although it worked in a terminal and in the tabs of
  Automatic Review. herdr-scrum now asks `$SHELL` once for its `PATH`, for at most 10
  seconds and out of sight. If that fails, the old `PATH` is used, and the output of a
  command that fails says so. In a terminal nothing changes. `. ~/.nvm/nvm.sh &&` in
  front of your commands is no longer needed.
- A Definition of Done check that runs into its timeout is stopped together with
  everything it started. Only its shell was, so its other processes went on, and
  the check was not over before they were. A check that leaves a process in the
  background no longer waits for it either.
- A Definition of Done check or `[worktree] setup` no longer fails with `File exists`
  because of a temporary file that an earlier herdr-scrum left behind when it was
  killed. That happened when the system gave its process id to a new one, and kept the
  item in Review or Ready. Such files are now passed over and stay as they are.
- The TUI shows the result or error of every action. It came last in the header, so
  a long sprint name or Product Goal left no room for it, and a key that did not
  apply seemed to do nothing. Now it has the whole line, and ends in `…` if it is
  still too long.
- The TUI no longer replaces warnings and errors with the item count when it
  reloads. They stay until the next key or the next message. What a background
  start or merge reports while a form is open is shown after that is closed.
- A sync no longer returns an item to Review, aborts its review or closes a tab with
  the same number because its agent runs in another Herdr session. Each session only
  knows its own agents, and such an agent looked as if it had exited. Automatic Review
  goes on in the session of the item's agent; the board shows its state, and that of the
  checks, in every session.
- The same holds for items started or linked outside Herdr, and for Reviewers and
  Finalizers that you start from another session than that of the item. Such an item
  belonged to every session, and such a Reviewer or Finalizer to the session of the
  item. Now each records the session that it was started in, and only a sync there says
  that it has exited or closes its tab. The database moves to schema v28. What was
  started before the upgrade is treated as before.
- When a Herdr session has ended, the other sessions look after its items. Nobody did: an
  item stayed In Progress although its agent was gone and kept its place in `[wip_limits]
  in_progress`, a review or merge stayed pending, and Automatic Review never took its next
  step. Now whichever session notices first starts the checks and the next step of an
  Automatic Review at once. After nobody could reach the session for about two minutes, its
  agents count as exited, with the same result and notifications as for an agent of this
  session. An update of Herdr also interrupts a session for a moment; if it is back before
  that, nothing changes. A merge in such a session also keeps the ones behind it waiting for
  those two minutes. The database moves to schema v34, which records since when a session
  cannot be reached.
- What you do with an item no longer closes or marks what belongs to somebody else in this
  Herdr session. Every session numbers its workspaces, tabs and panes from 1, so the tab
  of an item that was started in another session has the number of some other tab here.
  Done, Cancelled, a merge, `item unlink`, archiving, a transfer and the end of a sprint
  closed that one, and badges were written to its pane. Now the tab of the item stays
  open, and a line such as `the tab of S-1 stays open in the Herdr session work` says
  where; on the command line it is a warning on stderr. When Automatic Review accepts or
  returns such an item, the history (`tab_left_open`) and the details keep the line. Within
  one session, and for items that were started before sessions were recorded, nothing
  changes. If the other session has ended, its tabs are gone with it, so neither the line
  nor the event appears.
- From another session, `item prompt` and `p` refuse to send a message, which could reach
  somebody else's agent, and `item focus` and `f` say in which session the item is. If that
  session has ended, the former say how the item gets a new agent in this one, and the
  latter open the worktree of the item, or say that it has none. Start and Rework begin with
  a new agent, as before, and no longer ask or close what has the same numbers here. A
  Finalizer or a tab for checks is not opened in somebody else's workspace. `item link` drops
  what the item had in the other session.
- The card, the details and the standup (`standup`, its `--json` and `t` on the board) no
  longer show how somebody else's agent is doing. For an item of another Herdr session, or
  of one that has ended, they showed the status of whatever agent has the same pane number
  in this session, such as `● blocked`. Now such an item has no agent status here, and
  `agent_status` is `null`. Items that were started before sessions were recorded still
  show the agent in their pane.
- In `shared` mode a board has one workspace in each Herdr session. It used to take a
  workspace of another session with the same number for its own, renamed it, opened tabs
  in it and wrote its summary there. The database moves to schema v30, which records the
  workspace for each session.
- Outside Herdr, `HERDR_SESSION` selects the session for `watch install` and `doctor` as
  it does for the `herdr` command. They always took the default session.
- The TUI no longer misses what another process writes while it reloads. Such a
  change, for example a verdict or a move by an agent, only appeared with the next
  periodic reload, up to `[ui] refresh_secs` (default 10 seconds) later.
- The board shortcut works from everywhere. While the board was open in another
  tab or workspace, nothing on the screen changed. Now the open board moves to the
  pane you are in, with the form you were filling in, the selected item and the
  view, and the tab it leaves looks as it did before. `q` leads back to the pane
  where you pressed the shortcut, zoomed if it was. If Herdr cannot move the board,
  the shortcut takes you to it.
- Closing the tab or workspace of an item no longer closes a board in it, for
  example when the item's merge is finished. The board moves to a tab of its own
  first; if it cannot, the tab or workspace stays open.
- In the worktree of an item, the board shortcut and the CLI use the board of the
  repository. They used to create a second one, named after the worktree. A
  worktree that already has such a board keeps it until you archive it.
- Processes that run the Facilitator at the same time no longer send a reminder twice.
- `doctor` also warns about overrides for unknown boards while the database has
  no board at all.
- `item block --reason` no longer fails on an item that is blocked by its agent.
  That happened when the agent needed approval to run the command and a sync ran
  in the meantime; the reason was lost.
- An item whose agent ran `item unblock` itself no longer stays In Progress after
  the agent stops, if no sync had seen the agent work in between.
- An item handed back to an agent that is already working no longer stays In
  Progress, without a notification, after the agent stops while the board is
  closed. `item move KEY in-progress`, `item unblock` and `item rework` now look at
  what the agent is doing, as do the same actions in the TUI. If it is Waiting for
  Approval, the item shows as Blocked at once and the command says so.
- The TUI no longer advises `--force`, which only the CLI has, when it refuses to move,
  start, return or accept an item: because of open dependencies, the Definition of
  Ready, the Definition of Done, checks that are still running, or a finalizer that
  rules out bulk Done. It says what you can do on the board instead, with your own key
  bindings, and in Chinese with `[ui] locale = "zh"`. The rules a card misses are
  translated in the details, too. The errors of the CLI stay as they were.
- The swimlanes (`W` in the TUI) no longer cut an item key in the middle, which made
  `S-22` look like `S-2`. A cell shows only whole keys and counts the rest, as in
  `S-20 S-21 +3`, or shows only the number if it is too narrow for a key. A long lane
  name ends in `…` and keeps its number of items, and an emoji in it no longer shifts
  the columns.
- The key hints in the overlays of the TUI, the `FIELD` / `VALUE` headings of its forms,
  `empty` in a column, the secondary text in the details and the borders of the columns
  that are not selected can be seen in the default theme. They used the terminal's dark
  gray, which Tokyo Night makes almost as dark as its background. The key hints now have
  the colour of those in the footer. `theme = "mono"` still uses only the colours of the
  terminal, with gray instead of dark gray for the text.
- The columns of the TUI show their number of items in a narrow window too, also with the
  Cancelled and Archived columns. It was cut off first, for example at 80 columns. Now the
  status is shortened instead, as in `In Pr… (12)`.
- An overlay of the TUI keeps its left border over Chinese titles. Where the border
  covered the right half of a character, it was missing from that row. A character that
  is covered by half is now a space.
- The overlays and the panels of the TUI keep their right border around long Chinese
  text. A character at the end of a line could reach one column too far and cover it, for
  example in the standup, the Sprint Review and the Retrospective. Long lines are now also
  aligned with the text above them there, in the planner and in all fields of the details.
  The dialog that closes a sprint grows with a long Sprint Goal, which used to push the
  goal's outcome out of it.
- The overlays of the TUI scroll back with the first key, however often you went on at the
  end of the text. In the full details and the help, `End` used to disable `k` and `PageUp`.
  In the standup, the Sprint Review, the previews and the planner, every key past the end
  had to be taken back first.
- With `[ui] locale = "zh"`, everything that the board itself says about an action or a
  reload is in Chinese: in the header and in the standup, Sprint Review and
  Retrospective. Most of it was in English. The errors and warnings of the store, the
  services and Git that follow it stay in English, as in the CLI, except for the next
  point.
- With `[ui] locale = "zh"`, the board also says in Chinese why it does not start, review,
  return or accept an item: because of its status, because it is archived, reviewed or
  merged already, because its agent is still there or Waiting for Approval, or because of
  the repository or the Base Branch. In both languages it names the key that helps, such
  as `U` to unlink an item, where it used to name a command. The errors of the CLI stay as
  they were, and so does what Git, Herdr and your own commands say when they fail.
- With `[ui] locale = "zh"`, all other fixed text of the TUI is in Chinese as well: the
  names of the fields in the details, the kind of an item, the state of its agent, due
  dates and points on the cards, the history with the notes that the board itself writes
  into it, the headings and values of the forms, the hints of the planner, and the whole
  standup, Sprint Review and Retrospective. The documents that are written to `docs/`
  stay in English, like the CLI. The contents of the fields are aligned next to Chinese
  names, and so are the columns of the sprint list (`V`) next to Chinese sprint names.
- The board can be read in a light terminal without any settings. Its default colours were
  made for a dark background, and on a light one the footer almost disappeared. The board
  now asks the terminal for its background when it opens, also in a Herdr pane, and takes
  a light variant of Tokyo Night if that suits it. Without a quick answer it is dark, as
  before, and nothing changes in dark terminals. `[ui] theme = "light"` or `"dark"`
  decides it for good; `"default"` and `"mono"` still work.
- The history in the details of an item shows local times in the same format as when the
  item was created and updated. They were in UTC. The output of the CLI, with `--json` as
  well, keeps UTC.
- The history calls a move that you take back with `Ctrl-Z` an undo, as a new `move_undone`
  event. It used to be an ordinary move, and one back to Ready could add a `dor_bypassed`
  event that said `--force`, as if somebody had overridden the Definition of Ready.
- `item finalize cancel` works while the finalizer is still starting. The finalizer got
  its brief all the same, and an item that was accepted automatically could be announced
  as one that could not be accepted.
- `restore` takes the backup of a board without any item. It refused it, although such a
  board can have sprints and a Product Goal.
- The swimlanes (`W` in the TUI) only show the items that match the filter, as the board
  does. They showed all of them. The title names the filter, and if nothing matches, the
  overlay says so.
- The columns of `boards`, `requirements list`, `report velocity` and `retro actions` are
  aligned next to Chinese names. A Chinese character takes two columns but was counted as
  one. Longer names are still shown in full.
- `plan --mode append --dry-run` shows the goal and the length that the active sprint keeps. It
  showed those of the plan, which are not used then.
- `hub status` picks the last problem, and the oldest unsent message, by their real time
  rather than by how their timestamp is written, so two problems in the same second no
  longer show the earlier one.
- A command that reads a joined board keeps what the hub has already told it when its three
  seconds are over in the middle of the next question. It only said then that the hub did not
  answer in time.
- A command that reads a joined board no longer calls it up to date when its three seconds are
  over while the newest copy is still on its way. It says now that the copy takes longer.
- A command that reads a joined board only calls it up to date once the main machine has said so.
  Until now it concluded that from three seconds without a new copy, which was wrong when the main
  machine was busy or could not send its copy. The main machine confirms about every two seconds
  that the last copy is still the newest, as long as somebody looks at the board. So a command
  goes on as soon as it has heard that instead of waiting for three seconds, but also waits for it
  if another command has just run. If the main machine is too busy to answer, the command says so,
  and no longer that it has no live connection. This needs the new version on both computers and on
  the hub; with an older one, all is as before.
- A main machine sends the newest copy of a shared board again if the hub has lost it, for example
  after a backup of the hub was restored. Until now it did so only after the next change.
- Changes to a large shared board reach the other machines within seconds. Now and then they
  took up to a minute, because the main machine waited for machines with a slow connection. These
  now finish the copy that they are getting and go on with the newest, also if one takes several
  attempts. This needs a hub that keeps replaced copies; with an older one, all is as before.
- On another machine, a base branch that could not follow leaves nothing half done and says why in
  three more cases. If writing the files fails in the middle, such as on a full disk, they are put
  back, except for those that you have just changed. Changes that `git status` does not show
  (`--skip-worktree`, `--assume-unchanged`) are named instead of an error of Git. After a rewrite
  on the main machine, its commits no longer count as yours once Git has forgotten them after 30
  days.
- On a board in `worktree` mode, an item whose branch exists, but has no worktree, is not
  checked in the main checkout any more. That lacks its work, so the checks could pass for
  code that has nothing to do with the item. `item check` and accepting are refused now,
  Automatic Review stops and leaves the item to you, and all of them give the command that
  opens the worktree again. A Rework records the commit of the branch.
- A worktree whose directory somebody deleted, while Git still has it on record, is created
  again at its old path when the item is started or restarted, returned for Rework with a
  new agent, a Reviewer starts, the work of another machine arrives, or the checks run
  (including accepting and Automatic Review). A warning says that uncommitted changes that
  were in it are gone. Only that worktree's registration is cleared, not those of others,
  and a locked worktree (`git worktree lock`, for example on a disk that is not mounted) is
  left alone with a refusal that says why. If the directory exists, but another branch or a
  detached HEAD is checked out in it, nothing is changed: the refusal gives the `git -C ...
  switch ...` command that switches it back to the item's branch.
- Under `[keys]`, an action can have the key of another one that you move to a different key, as
  with `new_item = "e"` and `edit = "x"`, and two actions can change places. That only worked for
  some actions, and never for two that change places.
- When an item that was done on another machine is returned because its merge has failed, the
  agent there gets the reason only once it can merge the newest Base Branch. Until now it could
  get it before those commits were there. It then merged the old ones, and the next merge failed
  for the same reason. If the commits do not get there, the item is in Review again and you are
  told why. Both machines need this version for that; with an older one it is as before. The
  database moves to schema v60 to record what a Rework waits for.

## [0.3.0] - 2026-12-26

### Added

- Start several items at once: mark Ready items with `Space` in the TUI and
  press `s`, or run `item start S-1 S-2 S-3`. The agents start in parallel, in
  `worktree` mode each in its own worktree. If any item may not start, none
  does and the error names every such item; once the starts are under way, one
  failure does not stop the others. With several keys `--json` prints a list.
- `board --overlay` shows the board in a Herdr overlay pane, or focuses the pane
  that already shows it. The plugin's "open board" action now runs it and
  `scripts/open-board.sh` is gone.
- An existing `~/.local/bin/herdr-scrum` link follows `herdr plugin update`.
  Herdr installs every update into a new directory and later deletes the old
  one, so the link would go stale and then break. A second `[[build]]` step
  (`scripts/refresh-cli-link.sh`) moves it to the new build. It never creates a
  link, and leaves one that leads anywhere else alone.
- Facilitator (M12, `[facilitator] enabled = true`, per-board
  `[boards.<slug>.facilitator]` overrides merged field by field): a rule-based
  step of `sync --watch` that escalates Waiting for Approval (10 min, once per
  wait) and Impediments (4 h, then daily) as `escalated` item events, sends a
  daily standup digest at `standup_at` (local time, caught up after sleep), and
  reminds about the sprint's end, missing Sprint Review / Retrospective and a
  board without an active sprint. It only notifies and records; it never
  changes the board (ADR 0001). `doctor` validates the section.
- `sync --all-boards` (with or without `--watch`): one process syncs every
  board; output lines and notifications name the board and JSON changes carry
  a `board` field.
- `sprint review` and `retro write` record `review_held_at` /
  `retro_held_at` on the sprint. `report impediments` and the retro
  *Impediments* section count escalations per blocked period (`escalations`).
- Schema v20 adds `sprint.review_held_at`, `sprint.retro_held_at` and the
  `facilitator_mark` table (reminder bookkeeping, not backed up).
- `sprint cancel --reason` ends the active sprint early: unfinished items
  return to the backlog (`sprint_cancelled` events), Done items stay, and the
  sprint (state `cancelled`) is excluded from velocity and forecasts.
- Scope changes: `added_to_sprint` / `removed_from_sprint` events; sprint close
  freezes mid-sprint `scope_added_points` / `scope_removed_points`, shown by
  `sprint close` and as a *Scope change* column in `report velocity`.
  `report burndown` adds a scope column and a burnup chart, and the TUI
  burndown draws a scope line.
- Timebox: overdue active sprints are flagged in the TUI header and by `sync`
  (`--watch` repeats hourly); `[sprint] auto_close = true` closes them.
- Forecast: `sprint start` suggests a capacity from recent velocity
  (`[sprint] forecast_sprints`, default 3) and the planner sizes plans to it.
- `report aging` lists in-flight work by time in status; `report impediments`
  turns block/unblock events into an impediment log, which also feeds the
  standup blockers (reason and age) and a retro *Impediments* section.
- Product Goal: `boards goal set|show|achieve|abandon` keeps one active goal
  per board plus history (included in backups). The TUI header shows it, the
  sprint planner is asked to serve it, and `sprint review` reports it.
- Definition of Ready (`[dor]`, per-board `[boards.<slug>.dor]`): acceptance,
  points, description, finished dependencies and a point cap. Unready
  Backlog/Ready items show `⚠ not ready` in the TUI, in `item show` (`dor`)
  and in `item list --not-ready`; Backlog -> Ready warns or (with `block`)
  refuses, `--force` bypasses with a `dor_bypassed` event.
- `item refine KEY` asks the planner backend (read-only) for acceptance
  criteria, an estimate and a split, confirms before writing, and creates split
  items as children (`--apply`, `--from FILE`, `--json`).
- `item estimate KEY [--runs N]` collects independent estimates and shows the
  range, median and divergence; a human picks the points.
- Sprint Review: `sprint review [--sprint NAME]` writes the Increment to
  `docs/review/<sprint>.md` (`--out`, `--print`, `--force`, `--json`). Only
  Done items that meet the Definition of Done enter the Increment; items whose
  DoD failed or was bypassed with `--force` are listed separately. Entries show
  the merged branch and the base-branch commit, which finalize now records
  (`item_finalize.merge_commit`). `--feedback "..."` (repeatable) adds each
  piece of feedback to the Product Backlog with `external_ref =
  review:<sprint>`. The TUI `I` key opens the review with `a` (add feedback)
  and `w` (write). `[sprint_review] tag = true` tags the base branch as
  `sprint/<name>` when a sprint closes (CLI and TUI).
- Retrospective loop: the new `improvement` item kind holds retrospective
  action items. `retro add-action` records one in the backlog (`external_ref =
  retro:<sprint>`), `retro actions` lists them, `retro write` carries open
  actions from earlier retros forward, and the sprint planner recommends
  pulling at least one open improvement into the next sprint.
- Definition of Done (`[dod]`, overridable per board with
  `[boards.<slug>.dod]`): entries are briefed to agents through the new
  `{definition_of_done}` placeholder (appended to custom briefs that omit it),
  judged one by one by the reviewer with `item review finish --dod-json`, and
  checked by the Review -> Done gate. Entries with a `check` command run in the
  item's checkout (its worktree in `worktree` mode); `enforce = "warn"`
  (default) reports failures, `"block"` refuses the move, and `--force`
  bypasses it with a `dod_bypassed` event. Check runs are recorded as
  `dod_checked` events. `item show` (`--json` → `dod`), the TUI details panel
  and the Done dialog show each entry as met, failing or unverified; `doctor`
  validates the configuration.
- Sprint Goal tracking: `item new/edit --goal-item` (and `goal_item` in planner
  plans) marks work that directly serves the goal, shown as `◎` on cards.
  `standup` opens with Sprint Goal progress, `sprint close --goal-met
  yes|partial|no [--goal-note]` (and the TUI `X` dialog, `g` to cycle) records
  the outcome and freezes goal-item progress, `report velocity` gains a Goal
  column and hit rate, and `retro write` includes the outcome.
- Burndown charts plot snapshots against the sprint's real dates, so a day
  without a snapshot leaves a visible gap instead of being squeezed out, and
  draw an ideal line from the sprint's capacity (or first remaining points) to
  zero. The TUI chart shows actual and ideal lines side by side; CLI
  `report burndown` marks the ideal position with `|` inside the ASCII bars.
- `report velocity` prints an ASCII bar chart of points done per sprint below
  the table.
- `report cfd` renders a sprint's cumulative flow diagram: daily item counts
  per status, rebuilt from the item event log (no schema change), as a Markdown
  table plus stacked ASCII bars or JSON. The TUI opens the same diagram with
  `F` as a multi-line chart. Only items still in the sprint and not archived
  are counted.
- A swimlane overlay (`W` in the TUI) groups the items currently shown on the
  board into lanes and lays them out across the six statuses. Lanes group by
  item kind by default, and `g` cycles kind, label and agent; archived and
  cancelled items are skipped.
- `agent_language` selects the language used for every agent-facing brief
  (`item start`, `item review start`, and the finalize gate) and asks the agent
  to narrate, write `--note` text, and summarize in that language. `en`
  (default) and `zh` use built-in localized briefs; any other non-empty value
  keeps the English brief and appends an explicit instruction to answer in that
  language. It is independent of `[ui] locale`, which only localizes the TUI.
  A custom `[start] prompt_template` stays authoritative but still receives the
  language instruction.
- In `worktree` mode the built-in task brief now asks the implementing agent to
  commit its work on the item's branch (staging only the item's files) before
  reporting completion; the reviewer diff and the finalize merge only see
  commits. `shared` and `per-item` briefs keep the previous behavior: the
  reviewer reads the working tree and no commit is required. Custom briefs can
  use the new `{commit_instructions}` placeholder, which expands only in
  `worktree` mode; a custom `worktree` brief that omits it still gets the
  commit step appended.
- `[review] agent` sets the default reviewer kind. The TUI `v` form
  pre-selects it (falling back to `default_agent_kind`, then `claude`) and the
  dropdown can still change it; `item review start` uses the same default when
  `--agent` is omitted.
- Worktree Review warnings: moving an item into Review in `worktree` mode
  prints a warning when its checkout still has uncommitted changes (the move
  is not blocked). The same check covers CLI `item move`, TUI single/batch
  moves, and `sync` transitions. The reviewer brief now also asks the reviewer
  to inspect `git status` / `git diff HEAD`, because uncommitted work is not
  part of the branch and will not be merged by the finalize gate.
- Done finalize gate: when `[finalize] agent` is configured, accepting an item
  from Review starts a finalizer agent instead of moving it immediately. The
  agent merges the item's worktree branch into `base_branch` (default: the
  source checkout's current branch) with `merge_args` (default `--no-ff`), then
  calls `item finalize finish`. The finish command verifies the merge with
  `git merge-base --is-ancestor`, removes the worktree with
  `git worktree remove`, clears the item link, moves Review -> Done, and closes
  the implementation workspace/tab/agent last. Failures leave the item in
  Review with a `finalize failed` event. `item move ... done --force` bypasses
  the gate, bulk Done is rejected while the gate is enabled, and
  `review.auto_done` also routes through the finalizer. The TUI `d` flow runs
  in the background and shows `finalizing` / `finalize failed` on cards.
- Independent agent review: `item review start` spawns a reviewer in its own
  pane for an item in Review, hands it a read-only brief and a one-time token,
  and records the explicit verdict from `item review finish --verdict
  approved|rejected --token ...`. The implementing agent cannot forge a
  verdict. By default an approval stays in Review as `agent approved` for a
  human to accept; `[review] auto_done = true` lets it move straight to Done.
  Rejections leave the note on the item and keep it in Review. `item review
  show` lists rounds; `item review cancel` or leaving Review clears a pending
  round, and `sync`/TUI reload cancels reviews whose reviewer exited. The TUI
  adds `v` on a Review card, card/detail markers, and an approval-aware Done
  dialog.
- Archive events now record the previous status (`from review`, …), so
  historical cleanup stays auditable. `sprint close` reports archived
  unfinished items separately (count and points) instead of silently dropping
  them from the summary. `item archive` prints a warning when the item is
  Ready/In Progress/Blocked/Review, and the TUI says when a restored item
  belongs to a closed sprint (move it to the active sprint to continue).
- TUI: press `H` to show a dimmed Archived column (newest first) and `A` on
  marked archived cards to restore them. Archived cards are read-only for
  workflow actions until restored, mirroring the Cancelled column. Archiving
  items that already entered the flow (Ready/In Progress/Blocked/Review) asks
  for confirmation because they leave sprint accounting.
- `workspace_mode = "worktree"`: `item start` creates or reuses a Git worktree
  on branch `scrum/<board-slug>/<item-key>`, opens it as a dedicated Herdr
  workspace, and points the task brief's `{repo_root}` at the checkout.
  `shared` remains the default; `per-item` is unchanged. Worktrees are never
  removed automatically, and a failed start rolls back only the Herdr surface.
  A board whose `repo_root` is not a Git working tree falls back to the default
  mode and reports a warning instead of failing the start.

### Changed

- `item start` and the TUI `s` key refuse an item whose dependencies are
  unfinished, like a move to In Progress does; `item start --force` overrides
  this. They also refuse archived items.
- The dry-run prompt preview in the TUI scrolls.
- The plugin config is loaded once per operation and passed down instead of
  being re-parsed on every lookup. The TUI re-reads it on each reload (and
  `sync --watch` on each poll), so `workspace_mode`, WIP limits, gates and key
  bindings follow edits without a restart; a config that stops parsing keeps
  the last good one and reports the error instead of falling back to defaults.
  Theme, locale, mouse and refresh interval still apply at TUI startup.
- The TUI no longer reads the whole board's event history (including captured
  agent output) on every reload; the selected item's events are loaded on
  demand.
- `Ctrl-C` quits the TUI from every overlay, including the Done, archive and
  dry-run preview dialogs that used to ignore it. Overlays are drawn in the
  same order that decides which one receives keys, so the overlay on top is
  always the one that reacts.
- Agent sync rules moved out of the SQLite store into
  `domain::agent_sync_transition`, and Herdr agent statuses are parsed into
  an `AgentStatus` enum.
- Every status move now goes through one service (`service::moves`):
  dependency guards, the DoD gate, the finalize gate, WIP and uncommitted-work
  warnings and the Herdr badge/tab side effects are shared by CLI single and
  bulk moves, the TUI move picker, batch moves, the Done dialog, undo and
  `review.auto_done`. The TUI now reports WIP warnings on moves like the CLI.
- Schema v16 adds `item.goal_item`, `item_review.dod_json` and the sprint goal
  outcome columns. Newer migrations add columns idempotently.
- Schema v19 rebuilds `sprint` to accept the `cancelled` state and adds
  `cancel_reason`, `scope_added_points` and `scope_removed_points`.
- Event kinds are a typed `EventKind` in code (the column stays text); a test
  keeps the store's SQL literals in sync with it.
- `standup` blocker notes now read `blocked by human for 2d: <reason>`.
- Schema v18 adds the `product_goal` table.
- Schema v17 rebuilds the `item` table to accept the `improvement` kind (using
  SQLite's documented table-rebuild procedure) and adds
  `item_finalize.merge_commit`.
- Sprints are capped at 31 days (was 90), following the Scrum Guide's "one
  month or less". New and edited lengths, `plan` files, the planner and
  `default_sprint_days` all use the same limit. A planned sprint scheduled
  longer than that must be shortened with `sprint edit --days` before it can
  start; renaming or re-goaling an existing long sprint still works.

### Fixed

- Pressing the board shortcut again returns to the open board instead of
  stacking another copy on top, each of which had to be closed separately. Each
  board has at most one overlay pane, also when it is open in another tab.
- Several processes can open a new or outdated database at the same time. Each
  ran the migrations itself, and all but one failed with `duplicate column
  name`. They now wait for the first to finish.
- The TUI shows the result of a background start again. The start's own database
  write caused a second reload, which replaced the message with the item count
  before it was drawn.
- The cumulative flow diagram buckets events by local day instead of the UTC
  date, so evening work (after UTC midnight) no longer lands on the next day.
  `report impediments --sprint` and the retro *Impediments* window use the
  sprint's local days converted to UTC the same way.
- Accepting a `worktree` item no longer drops it back into Review after a
  successful merge. `item finalize finish` removed the worktree through Herdr,
  which also closed the item's workspace and killed the finalizer in it before
  Done was recorded. It now removes the checkout with Git, records Done, and
  closes that workspace as its last step. The finalizer's brief also makes sure
  that this build is the one that runs: it calls `herdr-scrum` by name if that
  leads here, and by its full path otherwise. A finalizer used to search the disk
  and could pick an older build, which would still finish in the old order.
- Starting an agent no longer fails now and then with `agent_pane_busy`. Herdr
  refuses while the shell of the new pane is still running a command from its
  startup files. Start, review and finalize now wait up to 15 seconds for it.
- Boards no longer mix up agents of items with the same number. Every board has
  an S-1 and all boards share one Herdr server, but both agents were called
  `scrum-s-1`. An item whose agent was gone followed the one of the other board,
  for example into Review, and two starts at the same moment competed for the
  name, so that one failed with `agent_name_taken`. The board is now part of the
  name: `scrum-<board>-s-1`, and likewise for `review-` and `finalize-`. Agents
  that are already running keep their names.
- Reviewer and finalizer tabs no longer linger after their round ends. The TUI
  reload loop and `sync` close the tabs of finished review/finalize rounds
  (including failed or cancelled retries), then close the board's shared
  `· scrum` workspace once Herdr reports no tabs left in it. The cleanup runs
  outside the round's own tab, so `item review finish` / `item finalize finish`
  are not killed while reporting their result.
- Accepting an item into Done now clears its implementation link and closes the
  shared-mode tab, including the direct path used when the finalize gate is
  disabled or has no worktree/link to merge, and `[review] auto_done`.
- A review or finalize round now belongs to one Review visit. When an item
  leaves Review its rounds are marked superseded, so after rework sends the
  item back through Ready/In Progress into Review, the previous rejection (or
  approval) no longer reappears as the current verdict before a new round
  starts. The rounds stay in `item review show` history; the board, the
  details panel and `--json` `current` report only the current visit.
- TUI cards no longer keep showing a stale review verdict (`agent rejected`,
  `agent approved`, ...) after the item leaves Review. The badge belongs to the
  Review column; `item review show` keeps the round as history, and the details
  panel still shows the last verdict once the item has left Review.
- `sprint close` no longer reopens archived unfinished items into the backlog
  or counts their points back into the closing snapshot; they keep their
  sprint/status snapshot and stay archived. The TUI close preview and `retro`
  now use the same archived-item accounting as the actual close.
- Work no longer gets stranded in a closed sprint. Reopening a Done item
  (Done → In Progress) whose sprint has closed moves it into the active sprint,
  or to the product backlog when no sprint is active; restoring a Cancelled item
  (Cancelled → Backlog) returns it to the product backlog; unarchiving
  unfinished work from a closed sprint applies the carryover `sprint close`
  would have done (Backlog, link cleared). Each re-plan is recorded as an
  event, and the closed sprint keeps the velocity it recorded. Schema v15
  repairs items already stranded this way by older versions.
- `sprint close` now ends the pending review/finalize rounds of carried-over
  Review items, like any other move out of Review, so no stale `reviewing`
  badge or pending round survives into the backlog.
- Badge refresh, badge clearing and managed-tab release resolve each item's
  actual workspace mode: an item that a `worktree` start placed in the board's
  shared workspace (non-Git fallback) is treated as shared, so its tab is
  closed and its badges no longer overwrite the workspace summary.
- TUI `Ctrl-Z` undo is refused while browsing a closed sprint, and now applies
  the same badge/tab side effects as a regular move.
- Store write transactions take the write lock up front (`BEGIN IMMEDIATE`),
  so concurrent writers (TUI, CLI, agents reporting verdicts) wait for the
  busy timeout instead of failing with `SQLITE_BUSY_SNAPSHOT`.

## [0.2.0] - 2026-12-11

### Added

- `item prompt` (CLI and TUI `p`) with `prompted` events, plus `--capture`
  for recording recent agent output as `agent_output`.
- `sync --watch/--interval/--notify/--capture`, desktop notifications for
  Review/Blocked transitions, and a `[notifications]` config section.
- `[start] prompt_template` / `prompt_template_file` with placeholders and a
  `doctor` check for unknown placeholders.
- `sprint edit`, `sprint schedule`, `sprint start --from-planned`, planned
  sprint hints, capacity, and a start-now/plan-only mode in the TUI.
- `plan --mode append`, backlog-aware planning and `existing_key` reuse.
- Requirements-document paths stored on sprints; `requirements list/show`
  merge linked documents with the directory scan.
- Item dependencies (`item depend/undepend`, `item list --ready`, move guard
  with `--force`), backed up and restored.
- Parent/subtask hierarchy (`--parent`, `--clear-parent`, cycle checks),
  soft archiving for items and boards, bulk moves, manual ranking and
  extended filters.
- Due dates, estimates and time spent, with `--overdue` and TUI rendering.
- Cross-board `item transfer` with copy/move semantics.
- Sprint snapshots, `report snapshot`, `report burndown`, `report velocity`,
  `report cycle`, `[wip_limits]`, and `retro write`.
- Prebuilt release workflow, `scripts/install.sh`, CHANGELOG, Dependabot and
  a scheduled `cargo audit`.
- Mouse navigation and click-to-select, `Ctrl-Z` undo for the last single-item
  move, and `[ui] refresh_secs` / `mouse` settings.
- `import markdown` for checklists and `import github` via `gh`, plus CSV and
  HTML exports and `--include-events` for JSON.
- Optional automatic backups from `sync` and TUI startup via `[backup]`
  (`dir`, `interval_hours`, `keep`).
- `[ui] theme = "mono"` for terminal-default colours.
- `[ui] locale = "zh"` for localized TUI chrome; CLI output stays English.
- `[ui] columns` for column order/subset and `[keys]` for single-character
  action bindings.
- TUI burndown chart (`B`) for the active or last closed sprint.
- Localized TUI modal/form hints and common status messages when
  `[ui] locale = "zh"`.
- Near-real-time TUI refresh by watching the SQLite database/WAL mtime.

### Changed

- TUI multi-select: Space marks items, `m` moves the marked set and `A`
  archives it.
- Archived items are excluded from lists, standup, exports, WIP counts and
  agent sync; `backup` still includes them.
- Sprint lists now order by `priority, rank, id`.
- CI now uses `--locked`, builds the release binary and checks the declared
  Rust 1.89 MSRV.
- Replaced `chrono` with the maintained `jiff` 1.1 for all date and time
  handling, so `cargo audit` is completely clean.

## [0.1.0] - 2026-12-10

### Added

- Initial MVP: SQLite store, six-column TUI board, item/sprint CLI, Herdr
  workspace/tab/agent start with status sync, standup reports, badges,
  `$EDITOR` editing, filters, requirements-to-sprint planning, export,
  backup and restore.
