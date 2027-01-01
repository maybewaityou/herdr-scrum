# Facilitator, notifications and background timer

[← README](../README.md) · **English** | [简体中文](facilitator-and-notifications.zh-CN.md)

## Facilitator

The Facilitator carries out Scrum Master facilitation in the background, so a
stuck agent, the day's progress and a due Scrum event are not missed
when nobody is watching the board. It only notifies the human and records its
own events, and does not message agents so far. It never changes an item's
status, order, points or Sprint scope
([ADR 0001](adr/0001-facilitator-never-decides.md); terms in
[`GLOSSARY.md`](../GLOSSARY.md)). It is off by default:

```toml
[facilitator]
enabled = true
standup_at = "09:00"         # local time; "off" disables the digest
approval_after_mins = 10     # Waiting for Approval -> Escalation
impediment_after_hours = 4   # Impediment -> Escalation
aging_after_hours = 48       # In Progress / Review -> one reminder; 0 turns it off
refine_below = 3             # fewer Ready items that can start -> refine the Backlog; 0 turns it off

# Any setting can be overridden per board; unset fields are inherited.
[boards.my-repo.facilitator]
standup_at = "off"
```

It is a step of every sync, so something has to sync regularly:
`herdr-scrum watch install` sets up the [background timer](#background-timer) for
that. `sync --watch` does it too while it runs, and a single `sync` runs the
Facilitator once. They can run at the same time without repeating a reminder.
`doctor` warns if the Facilitator is on for a board and neither the timer nor a
`sync --watch` runs it.

It sends its [notifications](#notifications) whether or not `[notifications]
enabled` is set. An archived board gets neither the Facilitator's reminders nor
desktop notifications about its items.

- **Escalations**: an agent that has been Waiting for Approval for 10 minutes is
  escalated once per wait (the clock restarts when the agent resumes). That can
  be the Developer Agent, a Reviewer or a Finalizer; the item [is in Blocked
  meanwhile](working-with-agents.md#when-an-agent-waits-for-you-in-review). An Impediment (`item block --reason`) is
  escalated after 4 hours, then at most once a day. Each one is an `escalated`
  item event, counted by `report impediments` and `retro write`. If the Developer Agent
  is on another machine, the reminder [names that
  machine](machines.md#while-an-agent-works-on-another-machine).
- **WIP aging**: the human is reminded once per visit to a status when an item
  has been In Progress or in Review for 48 hours (`aging_after_hours`). Leaving
  and coming back restarts the clock, and `0` turns the reminder off. How long
  it has stayed in its status is that of `report aging`; Blocked has its
  Escalations instead. Nothing is said while a review, checks or merge is
  underway or queued for the item, as nobody is needed then. The reminder names
  the item, its status, how long it has lasted and the machine it is on, with
  the alias in a notification where there is one, and is recorded as an
  `escalated` item event. It never moves the item or messages an agent.
- **Backlog refinement**: with an active sprint, when fewer Ready items can
  start than `refine_below` (default 3; `0` turns it off) while the Backlog has
  items, the human is reminded once a day. What can start is what
  `item list --ready` shows: every dependency is Done, Cancelled or archived, and the item
  is not in the start queue, on its way to another machine, or assigned to one.
  The reminder says how many Ready items can start and how many items are in
  the Backlog and, when a Definition of Ready is configured, how many of them
  do not meet it and what the three highest-priority Backlog items miss. It
  names those three by key and title and points to `herdr-scrum item refine`.
  It goes only to boards with item activity in the last 7 days, never to an
  archived board, and is kept as a daily mark like the Sprint reminders. It
  only reminds: no item is moved, changed or started, and `item refine` is not
  run.
- **Offline machines**: once a [machine](machines.md#while-a-machine-is-offline) has been
  offline for 30 minutes while items of the board are In Progress or Blocked on it, or [wait to
  start there](machines.md#queue-items-for-other-machines), one notification names all of them. It is not repeated until the machine was back and has gone
  offline again. The hub hears from nobody while it does not run itself, so a machine that a
  sync has just found offline gets two minutes to report first. Only the main machine of a
  shared board tells you.
- **Daily standup**: after `standup_at` a one-notification digest around the
  Sprint Goal (goal items done, open goal items, in progress / review /
  blocked counts). A poll that missed the time (the machine slept) sends it
  later the same day; at most once a day, never without an active sprint.
  Nothing is written to disk; `herdr-scrum standup` shows the full report.
- **Sprint events**: the day before the active sprint's last day (or on it,
  if that day was missed). Once that day has passed, once a day until you close
  or cancel the sprint; with `[sprint] auto_close = true` a sync closes it, so
  there is no reminder. From the day after a sprint closes, once a day
  until its Sprint Review (`sprint review`) and Retrospective (`retro write`)
  are held; a cancelled sprint only needs the Retro. These reminders keep the
  sprint name as it is in their text and quote `--sprint` inside the commands
  they show only when the shell needs it: `--sprint S1`, while a name with
  spaces or quotes still reaches the command as one word. They stop when
  the next sprint starts and never block starting it. Without an active sprint
  the board is reminded once a day, naming the key bound to `planner` under
  `[keys]` for planning the next one, or only `herdr-scrum sprint start` when
  it has no key. Reminders that need no active sprint only
  go to boards with item activity in the last 7 days.

Writing the document of a Sprint Review or Retrospective, in the CLI or the TUI,
records on the sprint that it was held (`review_held_at`, `retro_held_at`).
Printing or drafting one does not, and neither does finding a document there
already, unless you choose in the TUI to keep that. Which reminders were already
sent is kept in a separate table that is not backed up. `doctor` validates
`[facilitator]` and shows which boards differ from the global settings and where.

## Notifications

A desktop notification means that an item cannot go on without you. What agents or
Automatic Review deal with, such as a report that is reviewed next, is not announced,
and neither is what you do yourself. The header of the board [counts the items that wait
for you](board.md#your-turn) in any case. Two settings decide what you are told:

| You are told that | by |
|---|---|
| An item was approved and waits for you to accept it, unless `auto_done` accepts it | `[notifications] enabled` |
| An agent reported completion, unless Automatic Review takes it from there | `[notifications] enabled` |
| An agent stopped without a report, or ran `item block` | `[notifications] enabled` |
| Automatic Review stopped, for example because no Rework is left | `[notifications] enabled` |
| A review that you started ended with a rejection or without a verdict | `[notifications] enabled` |
| The merge of an accepted item failed, unless the item [goes back to its agent](review-and-merge.md#unmerged) for it or [new work is reviewed first](review-and-merge.md#reported-during-a-merge), or [Automatic Acceptance](review-and-merge.md#automatic-acceptance) could not accept an approved one | `[notifications] enabled` |
| A Finalizer [stopped without a result](review-and-merge.md#when-a-finalizer-stops-without-a-result) | `[notifications] enabled` |
| An item from the [start queue](working-with-agents.md#items-that-start-by-themselves) could not be started | `[notifications] enabled` |
| An item could not be started [on another machine](machines.md#start-an-item-on-another-machine) | `[notifications] enabled` |
| The [hub](machines.md#when-something-is-wrong) does not accept this computer any more, refuses it for good, is not a hub for herdr-scrum, or one of the two is too old | `[notifications] enabled` |
| A [message](machines.md#messages-between-machines) between your machines was changed on its way, refused by the hub, or has lost its file | `[notifications] enabled` |
| What [another machine has finished](machines.md#what-another-machine-has-finished) has to wait, or cannot be used | `[notifications] enabled` |
| The items of a machine that is [away](machines.md#take-a-machine-with-you), or [offline for too long](machines.md#when-a-machine-is-offline-for-too-long), were handed over to others | `[notifications] enabled` |
| A main machine is too old to know that this computer [is away](machines.md#say-it-on-the-machine-itself) | `[notifications] enabled` |
| Nobody goes on with an item that was [returned to another machine](machines.md#return-an-item-for-rework) | `[notifications] enabled` |
| An item of another machine [is finished](machines.md#when-the-item-is-finished), but its worktree or branch stays on this computer | `[notifications] enabled` |
| [Programs that an agent has left](working-with-agents.md#programs-that-an-agent-leaves-running) still run, because they could not be ended or may be yours | `[notifications] enabled` |
| What you [wrote to an agent on another machine](machines.md#write-to-an-agent-there) was not delivered | `[notifications] enabled` |
| An agent, Reviewer or Finalizer is Waiting for Approval, on a board without the Facilitator | `[notifications] enabled` |
| An agent, Reviewer or Finalizer has been Waiting for Approval for too long | `[facilitator] enabled` |
| An Impediment lasts, a Scrum event or the daily standup is due, or the sprint is overdue | `[facilitator] enabled` |
| An item has stayed In Progress or in Review for longer than `aging_after_hours` | `[facilitator] enabled` |
| Fewer Ready items can start than `refine_below` while the Backlog has items | `[facilitator] enabled` |
| A machine that works on items, or is to start some, has been offline for 30 minutes | `[facilitator] enabled` |

- Both are off by default. `[facilitator]` can differ per board; it needs
  [something that syncs regularly](#facilitator).
- That an agent is Waiting for Approval is said once per wait: with the Facilitator only
  after it has lasted for a while, and without it at once, such as `S-1 needs you: its
  Reviewer is Waiting for Approval`.
- You are told once, whether the event hook, the background timer, a TUI or a `sync`
  notices it first, and in whichever Herdr session. If the sandbox of an agent keeps
  its command from notifying you, the next sync does.
- If you have to see to it on another machine, the notification [names that
  machine](machines.md#while-an-agent-works-on-another-machine), by its
  [alias](machines.md#machine-aliases) if it has one. The title of an item and other text in
  the notification stay as they are.
- `sync --notify` does what `[notifications] enabled = true` does, for that one `sync`.
- What happened more than a day ago is not announced any more.
- A notification is titled `herdr-scrum · <board>`. It is sent by `[notifications]
  command`, or else by `osascript` on macOS and `notify-send` on Linux. If that fails,
  you see a warning, and everything else goes on.

```toml
[notifications]
enabled = true
# Optional: invoked as `<command> <title> <body>`.
# Defaults to osascript on macOS and notify-send on Linux.
command = "my-notifier"
```

## Background timer

What no agent triggers needs a regular sync: the Facilitator, automatic backups, items
whose Herdr session [has ended](working-with-agents.md#when-a-session-has-ended), and
queued items that can start because an agent disappeared unnoticed or because [their
machine](machines.md#queue-items-for-other-machines) is back. The background timer does that every
minute:

```bash
herdr-scrum watch install
```

This has launchd (macOS) or a systemd user timer (Linux) run a short process every
minute, from now on and after every login. It syncs all boards like
`sync --all-boards`, with automatic backups, and runs the Facilitator on the boards
that have it on. If this computer is connected to a [hub](machines.md), it then says that
the computer is online, asks for the others, exchanges messages with them and sends the
copies of [shared boards](machines.md#share-a-board) that somebody is looking at. It leaves
the boards of [other machines](machines.md#open-a-board-on-another-machine) alone, except that
it gets their copies while they are open here, starts and follows the agents that [work for
them](machines.md#have-agents-work-on-another-machine) on this computer, and tells them [how
these agents are](machines.md#while-an-agent-works-on-another-machine). It reads the
configuration each time, so changes apply at once.

- You install it once. Plugin updates move it to the new version.
- `watch status` shows whether it works, when it last ran and where its output is:
  in a log file on macOS, in the journal on Linux. If it does not work, `watch
  status` and `doctor` say why.
- While Herdr is not running, it leaves the boards alone. A standup digest that became due in
  the meantime follows later the same day.
- It asks one Herdr session, the one you install it from, or the default session if
  you do so outside Herdr without `HERDR_SESSION`. The agents that work for other machines
  start in this session. The Facilitator looks at the items of all sessions.
- It finds `herdr`, `git` and your notifier with the `PATH` of the shell that you
  install it from. If one of them moves elsewhere, run `watch install` again.
- On Linux, user timers only run while you are logged in, unless you enable
  lingering with `loginctl enable-linger`.

### Live connection

The timer asks the [hub](machines.md) once a minute. With the live connection, this computer
also hears within seconds when something happens on another machine, for example when one
goes online or offline, when an open board of that machine changes, or when its [Base
Branch](machines.md#the-base-branch-on-every-machine) has new commits. Without a hub nothing
changes.

`watch install` installs it next to the timer if this computer is connected to a hub. If the timer
was there first, `hub connect` adds the live connection and says so. It then has the `PATH` and
the Herdr session of the shell in which you run `hub connect`. Without a timer, `hub connect`
installs nothing and reminds you of `watch install`.

It is a process that launchd or systemd keeps running, `herdr-scrum hub run`. It does what
the timer does with the hub, only earlier. The timer then leaves that to it, and takes over
when it does not run.

- When the connection breaks, or nothing has come for a minute, it connects again by itself.
  Between two attempts it waits for a second at first, and for up to a minute later on.
- If the hub refuses only the event stream for good, while the rest still answers, the live
  connection goes on with the other requests. It tries the stream again after a minute, then with
  pauses that double up to an hour, and connects by itself once the stream answers again. When
  `hub status` finds the hub answering, it tries the stream again at once.
- When the hub refuses another request for good, such as another 4xx than a temporary one, or
  what answers is not a hub for herdr-scrum, it stops asking and says why and what to do in
  `hub status`. It goes on after `hub connect` or `hub status`; an update of herdr-scrum tries
  once more, and if the hub still refuses, it stays stopped until the next update. A revoked
  connection waits for a new connection code.
- After an update it ends within seconds, and launchd or systemd starts the new version.
- `watch status` shows whether it runs and where its log is, and [`hub
  status`](machines.md#see-your-machines) whether it is connected and what went wrong last.
- If this computer has been online without it for two minutes, your other machines [say
  so](machines.md#see-your-machines).
- `hub disconnect` and `watch uninstall` remove it. On Linux it also needs lingering to run
  while you are not logged in.

### `sync --watch`

`sync --watch` does the same while it runs, on an interval of your choice (default 10s,
minimum 1s; `--interval 5s`, `1m`, `1h`), and shows what happens: it reports every change that
agents caused since its previous poll, including those the hook or the TUI got to
first. It ends when nobody reads its output any more, as with `sync --watch | head`,
even if nothing happens on the board. If the board is [deleted](commands.md#delete-a-board),
it says so at the next poll and ends with exit status 1; a new board of the same repository
needs a new `sync --watch`. With `--all-boards` it goes on with the boards that there are.
