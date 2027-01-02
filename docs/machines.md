# Several machines

[← README](../README.md) · **English** | [简体中文](machines.zh-CN.md)

You can connect your computers to each other through a small service that you run
yourself, the hub. It is the project `herdr-scrum-hub`, whose README says how to run it.

This shows which of your machines are online, and makes sure that items are only
[assigned](commands.md#machines) to machines that exist. You can also [share a
board](#share-a-board) and [open it on the others](#open-a-board-on-another-machine), where it
follows every change, and where the clone of the repository [has the latest
commits](#the-base-branch-on-every-machine). You can also [start items
there](#start-an-item-on-another-machine). A board that you do not share never leaves its
computer. Without a hub everything works as before, and herdr-scrum sends no requests.

## Supported systems

| System | |
|---|---|
| macOS | supported |
| Linux | supported, with systemd for what runs in the background |
| Windows | in WSL 2, as on Linux; nobody has tried it on a real Windows computer yet |

In WSL 2, systemd has to be on, because what runs in the background needs it. Put this into
`/etc/wsl.conf`, then run `wsl --shutdown` in Windows and open the distribution again:

```ini
[boot]
systemd=true
```

Install Herdr, herdr-scrum and your agents inside WSL, and keep the repositories there.

**Every machine needs Git 2.30 or newer**, which Debian 11 has, for example. With an older one,
the [base branch](#the-base-branch-on-every-machine) of a board from another machine may not
follow, and nobody has tried the rest. `herdr-scrum doctor` prints the version and warns if it is
too old. Git 2.38 or newer also finds the [extra changes of merge
commits](review-and-merge.md#extra-changes); with an older one, `doctor` says that they are not
looked for. Only the main machine of a board needs it for that, because it does the merging.

## Connect the first machine

1. On the computer that runs the hub, register the first machine with the command
   `first-machine` of the hub, as its README says. That gives you a connection code, which
   starts with `hsc1.`.
2. On the first machine, run this and paste the code:

   ```bash
   herdr-scrum hub connect -
   ```

3. Then run this, unless you have installed the background timer before:

   ```bash
   herdr-scrum watch install
   ```

   The [background timer](facilitator-and-notifications.md#background-timer) tells the hub
   every minute that this computer is there; without it, the others see it as offline. The
   [live connection](facilitator-and-notifications.md#live-connection), which comes with it
   once there is a hub, brings changes here within seconds. If the timer was there first, `hub
   connect` has just installed the live connection, and says so.

`hub connect CODE` works as well, but leaves the code in the history of your shell. With
`-` it is read from the standard input, also from a pipe such as `pbpaste |`.

The first machine makes the key with which your machines will sign what they send each
other. Only this machine can add and remove others. If you lose it, register another one with
`first-machine --replace`; the hub then no longer accepts the old one. The new one has another
key, so `hub revoke` and `hub invite` each of the others again.

## Add another machine

On the first machine, choose a name of 1 to 32 lowercase letters, digits or hyphens:

```bash
herdr-scrum hub invite mini
```

This prints the connection code of `mini`. **The code is a key**: whoever has it can connect
as `mini`. It is only shown once, so pass it on in a way that nobody else can read, such as
your password manager, and do not keep it. `herdr-scrum hub invite mini | pbcopy` puts it
into the clipboard without showing it.

On the other computer, run `herdr-scrum hub connect -`, paste the code, and run
`herdr-scrum watch install` as above. If the code got lost, run `hub revoke mini` and invite it again.

## See your machines

```console
$ herdr-scrum hub status
hub: https://hub.example.com
  this computer: mac
  live connection: on for 3h
  messages: all sent
  machines:
    air   macos-aarch64  0.6.0  online
          no live connection for 3h, so it is up to a minute late; run `herdr-scrum watch install` on air
    mac   macos-aarch64  0.6.0  this computer
    mini  macos-aarch64  0.6.0  offline 12m
    vps   -              -      not connected yet
```

- A machine is offline when the hub has not heard from it for two and a half minutes. Its
  agents may still be at work.
- A machine that is online without a [live
  connection](facilitator-and-notifications.md#live-connection) asks the hub only once a minute.
  So it shows changes up to a minute late, and items that you start there begin later. Once that
  has lasted for two minutes, `hub status`, `doctor` and `M` on the board say so. This computer
  counts those two minutes itself, from when it first heard that the machine has no live
  connection; a query more than two and a half minutes after the previous one starts the count
  again. So it is never shown only if every query comes more than two and a half minutes after
  the previous one; if the other machine stays online without a live connection, running
  `hub status` again 125 seconds later shows it, with no board open.
  An update of the plugin, which interrupts the connection for some seconds, is not reported.
  Run `herdr-scrum watch install` on that machine; if it is still late then, `watch status`
  there says why. An older version of the hub does not know who has a live connection, so
  nothing is said.
- `hub status` asks the hub at that moment. The board shows what this computer heard last.
  That is at most seconds old with the live connection, and a minute with only the background
  timer. After two and a half minutes without news it shows `unknown`.
- `live connection` says since when this computer is connected (`on`) or not (`down`), or
  that nothing keeps it connected (`off`). The line below it has the last problem, which may
  be over.
- `messages` says whether the hub has all [messages](#messages-between-machines) from here.
- `away since` stands below a machine that you have [sent away](#take-a-machine-with-you).
- `may change the boards of this computer` stands below a machine that you have [allowed to do
  so](#which-machines-may-change-a-board).
- `--json` has the same for programs. Neither shows the token or the key. A machine with an
  [alias](#machine-aliases) is shown as `next-m6 (M6 主机)`, and `--json` has `alias` with the
  alias or `null`.

## Assign items

Once this computer is connected, an item can only be assigned to a machine that the hub
knows, in the CLI, on the board and in a plan.

- `M` on the board lists all your machines, and says which are online and which of these are [up
  to a minute late](#see-your-machines).
- An item that is assigned to this computer can be started here, as if it were not assigned.
  One that is assigned to another machine [starts there](#start-an-item-on-another-machine).
- An item that is not assigned gets the name of the main machine of a [shared
  board](#share-a-board) [once the work on it begins there](#items-without-a-machine).
- Items that were assigned to another name before keep it. They are marked `not registered`
  on the card, in the details, in `item show` and in `item list`. So are the items of a
  machine that you revoke.
- An agent can [split what you want into items](working-with-agents.md#have-an-agent-split-the-work)
  and propose a machine for each. You confirm all of it once.

### Items without a machine

You need not assign an item to see who does it. On a [shared board](#share-a-board), an item
without a machine gets the name of the main machine as soon as it goes to In Progress there,
whether you start it, queue it, move it by hand or open it again. All computers that show the
board then say `▣ next-m6`, also in Review and Done, and the history says `started on next-m6`. An
item whose agent could not be started stays without a machine.

- **The name stays.** If the item is Ready again, it also starts on the main machine again. `item
  edit KEY --clear-machine` cancels that, and so does queueing it with
  [`--anywhere`](#let-the-queue-choose-the-machine).
- **Nobody has assigned it, though.** On [another board](commands.md#move-an-item-to-another-board)
  the item is without a machine again. So is an unfinished one after you disconnect the main
  machine from the hub, or restore a [backup](commands.md#backup-and-restore) on a computer with
  another name: you can go on with it there as before.
- **You can still assign it** to that same machine, with `M` or `item edit KEY --machine next-m6`.
  From then on it is an assigned item like any other and keeps the machine in all these cases, and
  the history says `assigned to next-m6`. Starting it again, or editing something else, does not
  assign it.
- On a board that is not shared, or without a hub, no name is put down: there is only one computer.
  Items that were started before this version have none either, until they go to In Progress once
  more.

### Which machines get new items

The `config.toml` of the main machine can say so for each machine, by the name that it has at the
hub:

```toml
[machines.next-m6]
priority = 1      # 1 is the first and 5 the last; 3 if it is not set

[machines.next-m4]
max_difficulty = "medium"   # medium and easy items only; all if it is not set

[machines.cyber-arch]
assign = false    # nothing new is started on this machine
```

**`assign = false`** keeps new items away from a machine for good. If it is only gone for a while,
[send it away](#take-a-machine-with-you) instead.

- No item can be assigned to it, in the CLI, on the board or in a plan, and none can be started
  there. The refusal names the setting. An item that was assigned to it before stays so until you
  choose another machine.
- Items that wait for it in the [start queue](#queue-items-for-other-machines) leave the queue, and
  it is your turn.
- What was sent there before goes on: its agent can finish and report it, you can [return it for
  Rework](#return-an-item-for-rework), and you can [take it back](#take-an-item-back).
- With the name of this computer, it is about what you start here, also items that are assigned to
  no machine. If you queue those, [another machine gets them](#let-the-queue-choose-the-machine).
  What another main machine sends to this computer still starts: that is up to the settings over
  there.

**`priority`** says which machine comes first when [the queue
chooses](#let-the-queue-choose-the-machine) one. As soon as one machine has a `priority`, also
`priority = 3`, it does so for every item that you queue without a machine.

**`max_difficulty`** is the hardest [difficulty](commands.md#difficulty) that a machine takes:
`easy`, `medium` or `hard`. It gets items of this difficulty and easier ones. An item without a
difficulty counts as medium.

- [The queue](#let-the-queue-choose-the-machine) only chooses among the machines that take the
  item, however early another one comes by its `priority`.
- If you name the machine yourself, in the CLI, on the board or in a plan, a harder item is
  refused, and so is its start there: `S-7 is hard, and next-m4 only takes items up to medium`.
  Change the difficulty of the item or the setting, or choose another machine.
- With the name of this computer, harder items do not start here. If you queue one that is assigned
  to no machine, the queue [chooses another machine](#let-the-queue-choose-the-machine) that takes
  it, also without a `priority`. The start is refused without the queue, or if the board is not
  shared.
- An item that waits in the start queue leaves it, and it is your turn, once its machine does not
  take it any more, or no machine of the board does. That is so after you have changed its
  difficulty or a setting. An item that no machine takes cannot be queued in the first place.
- If you change the difficulty of an item so that it is too hard for the machine that it is assigned
  to, the change is saved, and a warning names the machine and its limit: the item cannot be started
  there. The CLI (also `plan --dry-run` and its `--json`), the board and the sprint planner preview
  say so, but not once somebody has started the item.
- What is at work on a machine goes on there, also with a Rework, however hard it turns out to be.

`hub status`, `doctor` and the list of `M` show what differs from the defaults, such as
`priority 1`, `up to medium` or `no new items` (on the board `P1`). `hub status` and `doctor` also
say after how long a machine [hands its items over](#when-a-machine-is-offline-for-too-long).
`doctor` warns about a name that the hub does not know when the hub answered this time. How many
items may be In Progress on a machine is a setting of its own,
[`[wip_limits.machines]`](sprints.md#capacity-and-wip-limits).

### Machine aliases

The board can show a machine under a name of your own, such as `M6 主机`, while commands and
settings keep its real name:

```toml
[machines.next-m6]
alias = "M6 主机"
```

- An alias may have uppercase letters, spaces and Chinese. Leading and trailing spaces are
  trimmed, and it must not be empty, contain control characters, or be wider than 20 display
  columns; a Chinese character takes two.
- Two machines cannot have the same alias, and an alias cannot be the name of another machine
  that has a `[machines.NAME]` section. A wrong alias is reported with the machine that it
  belongs to.
- On the board, the alias takes the place of the name wherever the machine is shown to you: on
  cards, in the header and status line, in swimlanes and charts, in the details, in dialogs, in
  the list of `M` and in desktop notifications. A notification uses the alias only where it names
  a machine; the title of an item, a note and other text stay as they are.
- The details and the item detail popup write `M6 主机 (next-m6)`, with the real name in
  parentheses, so that you know what to write in a command. The list of `M` writes the real name
  in the secondary colour after the alias. `hub status` writes `next-m6 (M6 主机)`, and
  `hub status --json` has `alias` for each machine, `null` when there is none.
- Commands, `[machines.NAME]` and `[wip_limits.machines]`, `machine` in JSON, the history of an
  item, task briefs and messages between machines keep the real name, and take no alias as
  input. An alias does not change the [colour](#machine-colours) of a machine, and the filter `/`
  finds items by both the alias and the real name.
- A change to the alias counts at the next refresh of an open board, without reopening it. The board
  and a command can [set it for you](#set-an-alias-or-a-colour).

**With several computers, set the aliases only on the main machine.** Each [copy](#share-a-board) of
a board has them, so the board looks the same on every computer that has joined it. A change arrives
with the next copy, and the board there need not be reopened. A joined board never goes by the
aliases in the `config.toml` of the computer that shows it: those count for the boards of that
computer itself, and for its `hub status` and notifications. If the main machine has an older
herdr-scrum whose copies have no aliases, the board shows the real names. If `config.toml` there
cannot be read for a while, the copies keep the aliases and colours that they have and no new copy
is sent because of it, whether the background timer, the live connection or a command that does a
Hub step; once it can be read again, a change arrives with the next copy.

### Machine colours

The board gives each machine [a colour of its own](board.md#cards). You can choose another one:

```toml
[machines.next-m6]
alias = "Mac M6"
color = "violet"      # or "#a98bfb"
```

These colours have a name:

| Name | Colour |
|---|---|
| `cyan` | cyan, between blue and green |
| `sky` | sky blue |
| `blue` | blue |
| `violet` | blue-violet |
| `lavender` | pale purple |
| `pink` | pink with some purple |
| `teal` | blue-green |
| `mint` | mint green |
| `indigo` | indigo, between blue and violet |
| `purple` | deep purple |
| `magenta` | purplish red |
| `rose` | rosy pink |
| `coral` | coral, between pink and orange |
| `orange` | orange |
| `brown` | brown |
| `silver` | silver grey |

- They can be read on a dark and on a light background, because each
  [theme](configuration.md#theme) has its own shade of them: on a light background all are dark.
  The theme `mono` takes the nearest colour of your terminal, where several names look the same.
- The first six, from `cyan` to `pink`, are those that the board itself gives to machines. It uses
  the others only if you choose them.
- `#rrggbb` is shown exactly as you write it in the dark and the light theme, so see for yourself
  that it can be read on both if you use both. With `mono`, which only has the colours of the
  terminal, the machine looks as if nothing were set.
- Uppercase makes no difference. Anything else is refused, and the message names the machine and
  says what you can write. There is no `red`, `yellow` or `green`, because these colours stand for
  states on the board; keep away from them with `#rrggbb` as well.
- A machine without a `color` looks as it always did, also when you choose one for another machine.
  Two machines may have the same.
- The colour is the same wherever the board shows the machine in one: on cards, in the details and
  the item detail popup, in the list of `M`, and in the preview of a sprint plan.
- A change counts at the next refresh of an open board, without reopening it. The board and a command
  can [set it for you](#set-an-alias-or-a-colour).

**With several computers, set the colours only on the main machine.** They come with each copy of a
board, as the [aliases](#machine-aliases) do, and a change arrives with the next copy. A joined board
never goes by the colours in the `config.toml` of the computer that shows it, but each computer shows
a name such as `violet` in its own theme. If the main machine has an older herdr-scrum whose copies
have no colours, the machines look as if nothing were set.

### Set an alias or a colour

You need not write either into `config.toml` yourself. The board and a command do it for you, on the
main machine:

- **On the board**, press `M`, select the machine and press `Ctrl-E`. If the item is at another
  machine, press it in the question that `M` asks then. In the form, `Enter` or `Space` on the colour
  opens a list where each colour has its look: first `automatic`, which leaves it to the board, then
  the names, and last `#rrggbb`, after which you type the six digits. Below the fields you see the
  machine as the cards will show it. An empty alias takes it away. Once you save, the board shows
  the change at once. Without a keyboard, tap `M Machines` at the bottom of the board and then [the
  buttons](board.md#mouse-undo-and-refresh).
- **With a command**, which shows what is set if you only give the name. `--json` prints that for
  programs:

  ```bash
  herdr-scrum hub machine next-m6
  herdr-scrum hub machine next-m6 --alias "Mac M6" --color violet
  herdr-scrum hub machine next-m6 --clear-alias --clear-color
  ```

Both change only `alias` and `color` of this one machine, and add its section if there is none yet.
Your comments, the order and all other settings stay as they are, and if `config.toml` is a link, for
example into your dotfiles, it stays one. Nothing is written if the alias or the colour is wrong, if
another machine has the alias already, or if `config.toml` has a mistake already; the message says
what is wrong. On a computer that shows the board of another machine, both say that you have to do
this on its main machine, and leave the settings here alone. Reading with `hub machine NAME` there
shows the alias and the colour from the copy even if `config.toml` here has a mistake.

### While a machine is offline

An item that is In Progress or Blocked on a machine that is offline says so on its card, and
for how long: `▣ mini · offline 5m`. After 30 minutes the status line names the machine and
these items too, as in `mini offline 42m: S-12, S-14`, also those that [wait for
it](#queue-items-for-other-machines) in the start queue, and the
[Facilitator](facilitator-and-notifications.md#facilitator), if it is on, tells you once. The
board stops saying so within seconds after the machine is back.

- Nothing else changes. The items keep their status and their machine, they count for its
  [limit](sprints.md#capacity-and-wip-limits) as before, and it is not your turn because of
  that.
- To have other machines go on with these items, [send the machine
  away](#take-a-machine-with-you). That can also happen [by
  itself](#when-a-machine-is-offline-for-too-long) after some time.
- While this computer does not reach the hub itself, it does not know which machines are
  offline. After two and a half minutes it shows and reports none.
- The board only says that a machine is offline on its cards and in the status line once this
  computer has seen for two minutes that it is gone. After the hub was down, it says that it has
  not heard from any machine for all that time, so until the machines report again, cards and the
  status line say nothing about it. A machine that reports within those two minutes never shows
  as offline. Once it does, the time counts from when the hub last heard from the machine, not
  from when the hub came back. `hub status` and the list of `M` show what the hub says right
  away.

### While an agent works on another machine

The board on the main machine shows an item whose agent [is on another
machine](#have-agents-work-on-another-machine) like one whose agent is here. The other machine says how the agent is as soon as that changes, and when it runs
`item block` or `item unblock`. With the [live
connection](facilitator-and-notifications.md#live-connection) on both computers this takes
seconds, without it a minute or two.

- The item [follows its agent](working-with-agents.md#how-an-item-follows-its-agent) by the same
  rules. Its card, the details, `standup` and the [count of what waits for
  you](board.md#your-turn) go by that.
- When an agent there needs you, the notification says where: `S-12 needs you: its agent on mini
  is Waiting for Approval`, or `S-12 needs you: blocked (on mini) · which key?` after `item
  block`. So do the reminders of the
  [Facilitator](facilitator-and-notifications.md#facilitator), and its daily standup with `S-12
  (blocked, on mini)`. Answer the agent in Herdr on that machine. What you deal with on the main
  machine, such as a merge that has failed, names no other. Neither does anything about an item
  that you have [taken back](#take-an-item-back).
- Only what the other machine says counts. That Herdr on the main machine does not know the agent
  means nothing. Once the other machine says that the agent has exited, the item goes to Review
  without a Completion Report.
- The card, the details and `item show` have the
  [steps](working-with-agents.md#how-far-an-agent-is) that the agent reports there. While the checks
  of the item run there, they say `checking`, and while these wait in the [queue of that
  machine](review-and-merge.md#check-queue), `check queue · 2 ahead`. Every machine that has [the
  board open](#open-a-board-on-another-machine) shows the same.
- Even with the live connection, steps and checks can be ten seconds late: however often they change,
  the other machine then sends only the last state. A Rework clears the steps on the main machine at
  once, and what the agent had reported before does not come back.
- If one of the two machines has an older version, there are no steps, and the agent is `working`
  while the checks run or wait. Nothing else changes.
- While the other machine is offline, the item stays as it is, with the last steps. As soon as the
  machine is back, the item catches up with what has happened there. A message that comes late does
  not undo a later one.

## Share a board

```bash
herdr-scrum boards share          # the board of this repository, or name one: share demo
herdr-scrum boards unshare
```

The computer on which you share a board is its main machine: the board stays there, and only
there can it change. The others get to see a copy. `boards`, the
[header](board.md#the-header) and the [list of all boards](board.md#all-boards) say which
boards are shared.

- The hub learns the name of the board and the first commit of its repository, by which the
  other machines will find their own clone. So the board needs a repository with a commit,
  and a shallow clone is not enough.
- Only one of your machines can share a board of the same name.
- After `boards rename`, run `boards share` again to give the hub the new name.

**What a copy contains.** Everything about this board: its items with their texts and
history, comments, reports, reviews and sprints, the paths of its repository and
worktrees, and [how its agents are](#open-a-board-on-another-machine). It also has all [machine
aliases](#machine-aliases) and [machine colours](#machine-colours) that are set on this computer. It
has nothing of
your other boards, no files of the repository, and none of the tokens with which
reviewers and finalizers answer. The copy is signed, so that a machine
notices if somebody has changed it, but it is not encrypted: whoever runs the hub can read
it. The same goes for the commits of the [Base Branch](#the-base-branch-on-every-machine),
which the hub gets once another machine has joined the board.

**When it is sent.** Only while another machine has the board open, or has [read it with a
command](#open-a-board-on-another-machine) in the last two and a half minutes, and only if the
board has changed since the last copy. The [live
connection](facilitator-and-notifications.md#live-connection) sends a change within seconds,
with at least two seconds between two copies. If one took long, the next one begins no earlier
than four times that long after it began, so that copies never fill a slow connection. Without the
live connection, the background timer sends changes once a minute. The board and the commands never
wait for that. However often an agent stops and goes on, that alone sends a copy every ten seconds
at most.

As long as somebody looks and nothing has changed, this computer confirms about every two seconds
that the last copy is still the newest. That is one short request for each board, and less often if
many are open at once.

**For a machine with a slow connection.** The hub keeps a copy for 5 minutes after there is a
newer one. So the machine can finish the one that it is getting, and then goes on with the newest,
without those in between. The main machine does the same with what it sends: it finishes a copy
that it has begun to upload, and sends only the parts that the hub still lacks, before it makes a
newer one. So a board that changes all the time does not keep a slow connection from ever
completing a copy. A hub from before that deletes the older copy at once. For the sake of
slow machines, changes to a large board, with a copy of more than 512 KB, then sometimes take up
to a minute to reach any machine. An update of the hub ends that.

**When it does not get through.** The header says `shared, copy failed`, and `hub status`
says why:

```console
  shared boards:
    demo  last copy 12m ago
          WARNING 40s ago: the hub did not answer in time; check the network and whether the hub runs
```

This computer tries again by itself, and only sends the parts of a copy that are still
missing. If the hub does not share the board any more, as after its data was cleared, items in
the [start queue](working-with-agents.md#items-that-start-by-themselves) that wait for another
machine leave it and become Your Turn. `boards share` shares the board again, and the other
machines join again.

**When you no longer want it.** `boards unshare` has the hub delete its copy. If the hub does
not answer, the board stays shared, and the command says so. Do this before you [delete the
board](commands.md#delete-a-board), which is refused otherwise, and before `hub disconnect`:
that only ends it on this computer, and the hub keeps the copy until you revoke the machine.

## Messages between machines

What one machine has to tell another about a shared board goes through the hub as a message.
This happens by itself, and no command waits for it. Only [going to an agent on another
machine](#go-to-an-agent-on-another-machine) and [changing a board from
there](#which-machines-may-change-a-board) are different: you wait for the answer, and what is not
picked up within 30 seconds is given up and has no effect later.

- **None gets lost.** A message stays in the database until the hub has it, and the hub keeps
  it for up to 30 days until the other machine has it. If one of them is off, messages wait
  and arrive in their order later.
- **None is acted on twice**, also if a computer is switched off in the middle.
- **They go first.** With the [live
  connection](facilitator-and-notifications.md#live-connection) they arrive within seconds,
  also while a large copy of a board is on its way, and without it within a minute or two. One
  that cannot be dealt with yet only holds up those about the same item.
- **Each is signed.** One that was changed on its way, or made up, is dropped, and you are
  [told once](facilitator-and-notifications.md#notifications).

`hub status` shows how many the hub does not have yet, and what went wrong last with one, in
either direction. That may be over:

```console
  messages: 3 not sent yet, the oldest for 5m
    last problem, 40s ago: the message `has` is not sent yet: the hub did not answer in time; check the network and whether the hub runs
```

## Open a board on another machine

On another computer that is [connected](#add-another-machine), run this in its clone of the
same repository:

```bash
herdr-scrum boards join           # or name the board: join demo
herdr-scrum boards leave
```

From then on, the shortcut opens the shared board there. The header says whose it is and how
old it is:

```text
read-only · main machine mac · 3s ago
read-only · main machine mac offline 5m · as of 14:02
```

- The board is found by the first commit of the repository, whatever the directory is called.
  It is refused in another repository, and in a shallow clone, until you run `git fetch
  --unshallow` there.
- The slug that the hub reports for the board has to be one that herdr-scrum makes: lowercase
  letters, digits and single hyphens in between, such as `herdr-scrum`. If the hub reports any
  other text, the join is refused and names the slug, and nothing of the board is left on this
  computer. Boards already here work as before.
- It is also refused if this repository already has items on this computer, because you would
  not see them any more. The command says how many there are and how to make room: archive or
  delete that board, or move the items to another one.
  Items that [came from the main machine](#have-agents-work-on-another-machine) do not count.
- `boards leave` deletes the copy and brings back what was there before. Agents that the main
  machine still waits for are not started any more.

**What you can do there.** Look at everything: the details, history, filter, swimlanes, reports
and charts. Each command that would change something is refused and says on which machine to do
it. So is each key, unless the main machine [lets this computer change the
board](#which-machines-may-change-a-board). Commands that only read, such as `item list`, `item
show`, `standup` and `report`, get the newest copy and read that. `f` and `item focus` go to
the agent of an item that this computer received, and [ask the other
machine](#go-to-an-agent-on-another-machine) for that of any other item. The Herdr ids recorded in
a copy belong to the main machine, and are never used here. The Start Queue on a copy shows the
choice of the main machine, by the settings there, also when it chooses another machine only
because an item is too hard for it. An acceptance that waits in the Check Queue of the main
machine shows how many runs are ahead there as well. After a Dispatch is over, a recorded link
belongs to the machine that has worked on the item last, not to the main machine.

**How the agents are.** An agent that works on the main machine looks the same as there: the card,
the details and `standup` say `working`, `checking`, `queued`, `idle` or that it waits for you, and
[the light](board.md#the-light-on-a-progress-bar) moves over the progress bar while it works or its
checks run. The main machine writes that down for the copy, so it can be ten seconds late, or more
[without the live connection](#share-a-board). An agent that has exited has no state any more, nor
do those of a Herdr session that does not run. If the main machine has an older version, there are
only the states of the agents on other machines.

**What does not happen there.** The agents, reviews, merges and queues, the end of the sprint,
notifications, reminders and backups are up to the main machine alone. The only agents there are
those that [work for it](#have-agents-work-on-another-machine). Keys, language, theme and WIP
limits are those of the computer that you are looking at; the [aliases](#machine-aliases) and
[colours](#machine-colours) of the machines are those set on the main machine.

**How new it is.** While the board is open, a change on the main machine appears within seconds.
What you have selected and opened stays as it is. The time in the header is that of the last
change, so on a quiet board it may be hours ago although all is well. For this, both computers
need the [live connection](facilitator-and-notifications.md#live-connection). With only the
background timer, a change takes a minute or two. If this computer runs neither, the header says
`not updated`. In both cases the status line says what to run.

**How new it is for commands.** The board need not be open: a command that reads the board, and
`boards`, ask the hub first. Then they wait until the main machine has looked at its board after
that, and has sent a new copy or confirmed the last one. It does so about every two seconds, so
each command takes about that much longer, and 3 seconds at most. On the standard error they say
whether you see the latest, which has every change from before the command:

```text
note: this is board demo of mac, up to date: nothing has changed there since 14:02 (3m ago); it can only be changed there
```

or only what was there at some time, and why:

```text
note: this is board demo of mac only as of 14:02 (3m ago); it can only be changed there
warning: there may be newer changes: mac has been offline for 5m
```

Nobody waits for a main machine that is offline or a hub that is out of reach. A main machine that
is busy may take longer than 3 seconds; run the command again then. One without a live connection
only looks once a minute, and the warning says so. Commands on your own boards never ask the hub.

If the main machine or the hub is from before copies were confirmed, a command takes a copy for the
newest once 3 seconds have passed without another one, and does not wait if somebody has looked
from this computer in the last two and a half minutes. That can be wrong while the main machine is
busy, so [update](updating.md) both.

**When nothing new arrives.** The board goes on showing the last copy, and says from when it
is. If the main machine is offline, or the hub is out of reach, it catches up by itself later. A
copy that is damaged, that is older than the one here or that the main machine has not signed is
not used.

**With different versions.** A copy from an older herdr-scrum can be opened, which changes nothing
on the main machine. One from a newer version cannot: the board names both versions, and goes on
once you have [updated](updating.md) this computer.

## Which machines may change a board

A [board from another machine](#open-a-board-on-another-machine) is read-only, because only its
main machine changes it. On the main machine you can let single machines ask it for a change, in
its [`config.toml`](configuration.md):

```toml
[machines.macbook-pro]
may_change = true
```

With the next copy, the header on that machine says `editable` instead of `read-only`:

```text
editable · main machine mac · 3s ago
```

**What you can do there.** These keys work as on the main machine and ask the same questions, and
so do clicks on their hints: accept `d`, return for Rework `w`, move `m`, block `b`, unblock `u`, new
item `n`, edit `e`, into the sprint or out of it `P`, up and down `[` `]`, archive and restore `A`,
and dependencies `a`. Every other key that changes something says that it can only be done on the
main machine.

The main machine does what it is asked for as if you had done it there: it makes the same checks,
refuses for the same reasons, and merges, notifies and goes on with the Start Queue afterwards.

**Until there is an answer**, the card says `sent to mac…`, and the status line also says what for.
The item stays where it is, and you can go on with others, but not change that one again. The answer
is what you would read on the main machine, and is usually there within a second if both computers
have the [live connection](facilitator-and-notifications.md#live-connection). The item moves with
the next copy, mostly within seconds, and stays selected, unless you have gone to another one
meanwhile.

- If the main machine is offline or the hub is out of reach, the board says so at once and sends
  nothing.
- If the main machine does not react within 30 seconds, nothing was changed.
- `no answer from mac` means that nobody knows whether it was done. Look at the next copy before you
  try again. If the answer comes later after all, you still see it.
- If the item is not any more as you saw it, the board says how it is now and does not try again.
- If the main machine has a version that knows nothing of this, the board stays `read-only`, and the
  keys say that an update there would help.
- You can change one item at a time. For several marked ones, go to the main machine.
- `Ctrl-Z` takes nothing back there, so a click on `Move` always asks first. Move the item back
  instead.
- If you close the board while it waits, the main machine can still do it, but not once the 30
  seconds are over.

**What you write there** is a new item, an edit, in the editor of this computer or [on the
board](board.md#edit-an-item-on-the-board), or the reason of a Rework. It is sent once you have finished it, and stays on this computer until the main machine has
it:

- The form stays open while it waits, and takes no other key than `Esc`. If nothing came of it, the
  form says why, and you can send the same again. If you have closed it, or the board, `n` or `w`
  opens it again with your text. An edit that is not saved is kept [as on the main
  machine](board.md#your-editor), and `e` goes on with it.
- The form for an edit closes once it is sent, and the card says what came of it. Once it is saved,
  you can edit the item again at once: you begin with what was saved, even if the card does not show
  it before the next copy. Only if you have closed the board and opened it again before that copy
  was there, `e` says that you have to wait for it.
- An edit sends only the fields that you have changed. If somebody else has changed one of them
  since you began, nothing is saved, and the board shows both texts, in the words that the cards and
  the details use. `y` sends yours, which then replaces the other one, `e` goes on in the editor, or
  on the board if you click it, and `x` discards what you wrote. `Esc` leaves it for later: `e` on
  the item shows it again. If they have changed it back by then, `e` goes on with what you wrote. If
  the item was archived meanwhile, the board says to restore it first; what you wrote stays until
  then, and `e` after restoring goes on with it. That is also so if you have sent yours with `y`.
- A new item is selected once the next copy has it. Without an answer, the form waits for a copy that
  shows whether the item was created, and sends nothing before that, so you never get two.
- Which machines and difficulties are possible is up to the settings of the main machine. Its
  refusals and warnings show here. When it refuses a change, a duration under a minute is counted
  in seconds: `20s` on the English board and `20秒` on the Chinese one. A minute and more reads as
  before, and a `0m` from an older main machine still shows, as `0秒` in Chinese. The CLI and
  `--json` also count these durations in seconds where they used to say `0m`, such as the refusal
  and its event note, `item show` while an agent is starting, and `hub status`.
- The form for a Rework begins with what the Reviewer or a failed merge had to say, as on the main
  machine. The agent there gets the reason, or a new one starts with it. If the item was archived
  meanwhile, the form says so: keep it open, restore the item on the main machine, then send the
  reason again with `[ Return for rework ]`. `Esc` would discard it. If you had closed the form
  while it waited, restore the item and press `w`.
- At most 256 KB can be sent at once, and an edit has the old text with it as well. If yours is too
  long, the board says how much has to go before it sends anything.

**What it cannot ask for.** To start an agent, write to it or begin a review, to push, to start or
close a sprint, to change boards, machines or settings, or to do anything with `--force`. That is up
to you on the main machine. There is no command for a request either, because an agent could use it
to accept its own work.

With [Automatic Review](review-and-merge.md#automatic-review), an item that you move to Review from
there is not reviewed by itself either, because that would start a Reviewer. The answer says so; start
the review on the main machine. When the agent reports the item, it is reviewed as always.

**Only allow a machine that you trust.** What is accepted from there gets merged, queued items start
after the merge, and what somebody writes into a description is what an agent works by.

- No machine is allowed by default, and only this setting changes that. Neither the hub nor another
  machine can switch it on.
- It is about all boards of this computer that the machine has joined. It is read anew for each
  request, so if you take it back, that counts from the next one on.
- For the name of the main machine itself it has no effect: that one can always change its boards.
  `hub status` and `doctor` say so.
- `hub status` and `doctor` say `may change the boards of this computer` for each machine that is
  allowed.

**At once or not at all.** A request has an effect for 30 seconds and is carried out once at most.
Nothing is kept until the main machine is back. With only the background timer, it looks once a
minute, so most requests come too late.

**The history says where it came from**, in `item show` and on the board, with the
[alias](#machine-aliases) of the machine if it has one. `item show --json` has the real name as
`from_machine`:

```text
2026-12-28T23:10:04Z  moved          review -> done, from macbook-pro
```

Checks, merges and the start of an agent go on after the other machine has got its answer. If
nothing comes of the request then, because a check fails, for example, the item stays in Review and
its history has the event `change_failed` with the reason. The same event is there, and no answer, if
the main machine refuses a request after it has already cancelled a Reviewer or a Finalizer that had
stopped.

[ADR 0008](adr/0008-the-main-machine-changes-a-board-for-others.md) has the reasons.

## The Base Branch on every machine

Once a machine has [opened a shared board](#open-a-board-on-another-machine), its clone gets
every new commit on the [Base Branch](working-with-agents.md#base-branch) of the main machine:
those of merged items and those that you make there yourself. The branch of the same name then
moves on to the same commit, and so do the files of a checkout that is on it.

This happens by itself, within seconds if both computers have the [live
connection](facilitator-and-notifications.md#live-connection), and otherwise within a few
minutes. A machine that was off gets all that it has missed at once. Nothing is fetched from
GitHub or pushed to it.

**Nothing of yours is overwritten.** The branch of the other machine stays as it is while

- a checkout that is on it has uncommitted changes, or untracked files where new ones belong.
  This includes [changes that `git status` does not show](#hidden-changes);
- a merge, rebase or cherry-pick on it is not finished;
- it has commits that the main machine does not have;
- it has commits that are not on the branch of the main machine any more, because the history
  was rewritten there;
- there is no such branch.

The commits arrive all the same. With the branch `main` they are at `hub/main`, where you can
look at them and merge them. Once nothing is in the way any more, the branch follows within a
minute, or at once with this command, which also says what is in the way:

```bash
herdr-scrum hub follow            # or name the board: hub follow demo
```

After a rewritten history it is up to you what to keep. `git log hub/main..main` lists what is
only on this machine. If you need none of it, run `git reset --keep hub/main` with `main`
checked out. How many of these commits are your own, `hub status` says also months later, when Git
has forgotten where `hub/main` was before.

<a id="hidden-changes"></a>**Changes that `git status` does not show.** If you have hidden a file
with `git update-index --skip-worktree` or `--assume-unchanged`, your change to it stays, and the
branch follows as long as the main machine does not change that file. Once it does, the branch
stays, and the reason names the file. `git ls-files -v` marks such files with an `S` or a small
letter. To let the branch follow, show the file again and then commit, stash or undo your change:

```bash
git update-index --no-skip-worktree config.local
git update-index --no-assume-unchanged config.local
```

**If writing the files fails in the middle,** for example because Git LFS has lost its connection,
everything is put back as it was, and it is tried again a minute later. What you have changed in
the meantime is not touched. If a file cannot be put back either, the reason says that it is not a
change of yours, and gives the command that puts it aside with `git stash`. It also works when one
of the files is already deleted in the index, and with spaces in their names.

**If the disk has too little room,** no file in the checkout changes. The new files are tried out in
`.git/objects` first, and those copies stay until the end, so for a while the files need room twice.
The reason says which disk it is and how much has to be free there. Every minute it is checked
whether there is that much, and the branch follows once there is. This only matters for very large
files, such as those of Git LFS. If writing the checkout fails because the disk is full after all,
because the system says there is a little more room than it gives, that is noted as well, with a
margin, and nothing is written again until there is that much either.

- The files are not written again before that, unless the main machine has new commits or an hour has
  passed. In that time you may have changed what Git LFS writes, for example.
- If not even the copies fit, nobody knows how much all files need. Then it has to be a little more
  than was written until the disk was full. Less than 16 MB are written again every minute.
- How much is needed is in the file `scrum-follow-room` in the Git directory of the checkout. It is
  removed once there is room or the branch has followed. To have the files tried out at once, delete
  it and run `hub follow`.

<a id="interrupted"></a>**If the process is killed while it writes the files,** or the computer goes
off, the next attempt puts back what was written and then follows as usual. You need not do
anything. Until then, Git may refuse to commit in that checkout, because `index.lock` exists.

- Files that you have changed after the interruption stay as they are. The reason names them,
  because they can also hold parts of the new version. Commit, stash or undo the changes, and the
  branch follows.
- Files that you have deleted or emptied after it stay like that as well. Git itself removes a file
  before it writes the new one, so a file that is missing or empty is put back only if that
  certainly happened before the interruption. If it cannot be told, for example because something
  else in the same directory has changed since then, the reason names the file, and
  `git checkout -- <file>` brings it back. If the file is a new one and empty, delete it.
- On a disk that does not keep exact dates, it can be told less often: HFS+ and FAT only keep whole
  seconds, so this also concerns what happened in the last two seconds before the interruption, and
  exFAT has no date for its outermost directory.
- What an interrupted attempt has already put back is noted as well. If you delete or empty it before
  the next one, it stays like that.
- If you have gone to another commit in the meantime, no old file is written there. The reason
  names what is left of the new version, except for files that you have changed since then: those
  stay as your uncommitted changes.
- What an attempt is doing is in the file `scrum-follow` in the Git directory of the checkout, until
  it is over. If that file is damaged or from another version, nothing is put back, and the reason
  says so.
- The files `scrum-half-written-<commit>` and `scrum-interrupted-<commit>` there name what is left
  for a commit. Once the branch has followed, those of other commits are removed; one for the
  commit that the branch is at stays as long as its files still differ.
- A killed attempt may also leave a directory `tmp_objdir-scrum-*` in `.git/objects`. Once it is
  a day old, the next attempt removes it when no process uses it any more, without waiting for
  `git gc`. Younger ones stay, because a process of this program may have just made it before
  locking it, and an older version uses it without a lock. Other directories stay.

**If Git gets stuck** while the branch is locked for this, it is given up after 10 seconds.
`hub follow` and `hub status` say so, and it is tried again a minute later. Git is then told to
end, and has 10 seconds for that. If there are locks that it may hold, it gets up to 60 more seconds
to remove them, because a busy computer may not get to that at once. Only after that is it killed. If
it has to be killed
then, the locks it left are removed when Git confirmed that this update holds them: the lock on the
branch, `HEAD.lock` of the checkout when it is on that branch, and in a repository whose references
use reftable `reftable/tables.list.lock`, also in the Git directory of a linked worktree.

**You need not remove any of these locks yourself,** also if Git was killed before it confirmed them
or the computer went off at that moment. Which files Git is about to lock is in `scrum-follow-locks`
in the common Git directory before it does so. The next attempt waits 10 seconds for what is left of
them and then removes it. Locks of another process stay: those from before or from later, and a lock
on the branch that is for another commit.

**If Git fails to move the branch** after the files were written, they are put back only if the
branch is still where it was. Git locks it again for that, so that nobody can move it in the
meantime. This waits for 2 more seconds at most, and then the files are put back all the same. If Git
is stuck there as well, it is told to end only once they are back: that can take as long as above,
but your files do not wait for it. If the branch has got the new commits after all, the new files
stay, also if you have already committed something on top of them. If the branch is anywhere else,
they stay as well, and the reason says where it is and which commit the files are from.

An attempt can also take long because it waits for a merge in the same repository, or because
Git LFS is slow. No other can begin until it is over, so after 3 minutes `hub status` names its
process and how to end it. That does no harm: [the next attempt tidies up](#interrupted).

**How far each machine is.** `hub status` on the main machine says it for all that have joined
the board, as far as they have told, and `--json` has the same. When a branch did not follow, it
names the machine and the branch, says how far behind it is, why it did not follow and what to do
there, which it translates from the code that the machine sent:

```console
  shared boards:
    demo  last copy 12m ago
          main on air: up to date
          main on mini: 1 commit behind; the checkout has uncommitted changes: /Users/me/demo has uncommitted changes; commit, stash or undo them on mini
```

`hub status --json` has `behind` and, in `not_followed`, `branch`, `code`, `reason` and `advice`,
or `null` when the branch followed or the other machine is an older version that does not say
why. `problem` in a machine says why the last message about the Base Branch to it was not sent,
such as that the commits are more than 64 MB. Then it keeps the old hint, main on mini: 1 commit
behind; what it lacks has arrived, but the branch stays as it is, and `herdr-scrum hub status` on
mini says why, and you ask there. The list of `M` on the board shows `main does not follow` and
the same reason and advice in its language. An older main machine ignores the reason and shows
what it did before. The reason is on one line, also in `--json` and in the list of `M`: line
breaks and the whitespace around them
become one space, while other whitespace stays as it is, so a `git -C` command in the reason
keeps a path with two spaces in a row. A temporary directory that changes from one attempt to
the next (`tmp_objdir-scrum-*`) is left out once, so the same failure is sent to the main
machine only once.

The joined machine itself shows the reason too:

```console
  joined boards:
    demo  on mac, as of 14:02
          main is 1 commit behind and stays as it is: /Users/me/demo has uncommitted changes; what has arrived is at hub/main
```

The reason is on one line here too, also in `--json`, even when Git returns an error with several
lines or a file name has a line break.

- Which branch it is depends on the settings of the main machine. Without a `base_branch`, it
  is the one that the main checkout is on, so set one if you switch branches there. It must be a
  local branch: if the setting names a remote-tracking branch or a tag, `hub status` says what
  to set instead, in the words of dispatch.
- The branch only goes from the main machine to the others. Commits that you make on it
  elsewhere stay there.
- A machine gets at most 64 MB at once. If it lacks more, `hub status` on the main machine says so
  under the board; fetch the commits there with Git, and run `boards join` again, which tells the
  main machine what is there now.

## Have agents work on another machine

The main machine can dispatch an item to a computer that has [joined its
board](#open-a-board-on-another-machine). That computer starts an agent on it by itself, and
tells the main machine whether it has started, and from then on [how the agent
is](#while-an-agent-works-on-another-machine). Reviews, merges and what is Done stay with the main
machine.

### Get a computer ready for it

Before a computer gets its first item, make sure that it has:

- **A clone of the repository** in which you have run `boards join`. It need not be up to date.
- **Your name and email for Git**, `git config --global user.name` and `user.email`. Without
  them the agent cannot commit there, or commits under a name that is not yours.
- **The agent**, installed and logged in. Start it there once yourself, because some ask
  something the first time.
- **Herdr, open** in the session in which you have run `herdr-scrum watch install`. The agents
  start in that session, whichever others are open.
- **Its own [`[agent_args]` and
  `[extra_agent_args]`](working-with-agents.md#agent-kinds-and-arguments).** Those of the
  main machine are never sent. Without the arguments that skip confirmation, the agent stops at
  its first question and waits for somebody at that computer.
- **The files that Git ignores** and the work needs, such as `.env`. Put them into the clone
  there, and name them in [`.worktreeinclude`](working-with-agents.md#prepare-a-worktree), so that
  every worktree gets them. The tools that the setup and the checks use have to be there as well.

### Start an item on another machine

```bash
herdr-scrum item start S-12 --on mini   # assigns it to mini as well
herdr-scrum item start S-12 S-14        # each on the machine that it is assigned to
```

On the board, `s` does the same for an item that is assigned to another machine, also for
several that are marked: the dialog says on which machine each of them starts. You do this on
the main machine of a [shared board](#share-a-board). Both computers need the background timer,
or better the [live connection](facilitator-and-notifications.md#live-connection): run
`herdr-scrum watch install` on each. `--on` with the name of this computer starts the item here.

The commits of your base branch that the other machine lacks are sent along, so you need not push
or pull anything. So is what somebody [has already done on the
item](#earlier-work-on-another-machine). Anything else that is not committed, or only on another
branch, stays here.

**Until its agent works.** The item stays Ready, and its card says `▣ mini · starting`. The
details and `item show` say for how long. It cannot be started a second time meanwhile, and
by hand you can only cancel it or [take it back](#take-an-item-back): it goes to In Progress by
itself as soon as `mini` says that the agent has started. The history has both.

**What does not work yet.** A machine that lacks more than 64 MB of commits cannot get them this
way: `hub status` on the main machine says so, and you update its clone and run `boards join`
there again.

### Queue items for other machines

The [start queue](working-with-agents.md#items-that-start-by-themselves) also takes items that
other machines work on. So you can hand out all the work at once, and each item goes to its
machine as soon as it can start there:

```bash
herdr-scrum item start S-20 S-21 S-22 --queue             # each where it is assigned to
herdr-scrum item start S-21 S-22 --on mini --queue        # assigns them to mini first
```

An item is sent once everything it depends on is Done and
[merged](working-with-agents.md#items-that-start-by-themselves), its machine is online, and that
machine has room. It begins at the commit that the base branch here is at by then, so its worktree there
has the merged work it depends on, wherever that was done.

- **Room** is counted for [each machine by itself](sprints.md#capacity-and-wip-limits), with the
  same count as everywhere: In Progress, plus items on their way. An item that is dispatched
  there takes up a place from that moment on, before its agent works. A machine that is full or
  offline only holds up its own items: those for other machines and for this computer go on.
- **While its machine is offline**, an item waits, for days if necessary. Nothing has failed, and
  it is not your turn. It is sent by itself once the machine is back.
- **What an item waits for** is in the details, in `item show` and in the dialog: `queued to start
  on mini · waits for S-20`, `· waits until it is online`, `· waits for room there, 2 ahead` or
  `· next once it has room`. The card has less room and says `starts after S-20`, `once mini is
  online`, `on mini · 2 ahead` or `next on mini`.
- **To call it off**, press `s` on the item, then `c` and `y`, or run `item unqueue S-22`. That
  works until its agent is at work there, also when the item is on its way already: the other
  machine then stops what it has begun. The item stays Ready and assigned.
- **If it cannot start there**, for one of the reasons [below](#when-it-does-not-start), it leaves
  the queue, and the next one gets its place. The same goes for an item that no machine can get
  any more, because you have revoked or [excluded](#which-machines-get-new-items) its machine or
  ended the sharing, because the machine has left the board, or because the item is [too hard for
  it](#which-machines-get-new-items).

The queue never gives an item to another machine than the one that you have assigned it to.
Nothing has to be open for it: the background timer sends what is due once a minute, and the [live
connection](facilitator-and-notifications.md#live-connection) within seconds.

### Let the queue choose the machine

You need not assign each item. Say which machines come first, and the queue hands out the rest:

```toml
[machines.next-m6]
priority = 1

[machines.mini]
priority = 2

[wip_limits]
in_progress = 2
```

```bash
herdr-scrum item start S-20 S-21 S-22 --queue             # those without a machine go to any
herdr-scrum item start S-20 S-21 --queue --anywhere       # these do, whatever the settings say
```

The queue chooses for the items that are not assigned to a machine, if the board is shared and
the `config.toml` of the main machine has a [`priority`](#which-machines-get-new-items) for at
least one machine or `assign = false` for this computer. If this computer only has a
[`max_difficulty`](#which-machines-get-new-items), the queue chooses for the items that are harder,
and the others start here. All of that counts for `s` on the board as well. `--anywhere` asks for
it without such a setting, and cancels the assignment of items that have one. Otherwise, and always
without `--queue`, items without a machine start on this computer, and [get its
name](#items-without-a-machine) with that.

- **Which one.** Once everything the item depends on is Done, it goes to a machine that has joined
  the board, is online, has room, is not [away](#take-a-machine-with-you), is not excluded with
  `assign = false`, and takes items of this [difficulty](#which-machines-get-new-items). The one
  with the first `priority` gets it; among several, the one with the fewest items at work, then this
  computer, then the first by name. This computer always counts as online, but is passed over while
  no Herdr session on it can be reached.
- **If there is none**, the item waits, and goes to the first machine that comes online or gets
  room. The first in the queue chooses first. An item that is assigned to a machine waits only for
  that one, and does not hold up the others. If the item is too hard for every machine of the
  board, it leaves the queue and is your turn.
- **Without `[wip_limits]`** every machine always has room, so all items go to those with the first
  `priority` for as long as one of them is online.
- **What you see.** The card says `▣ any → next-m6` for the machine that it would be now, or `▣ any
  machine` while there is none. The details, `item show`, the dialog of `s` and `--dry-run` say
  `chosen by the queue, now next-m6`, and what the item waits for, such as `waits until a machine
  is online`. That can change until the item starts.
- **Once it is chosen**, the item is assigned to that machine and stays with it, and its history
  says `the start queue chose next-m6`. If it is this computer, the item [gets its
  name](#items-without-a-machine) once its agent has started, and the history does not add that it
  started there. If that agent does not start, your next start is in the history as usual.
- **If it cannot start there**, it leaves the queue and is your turn. It is not tried on another
  machine. If the machine goes offline or gets full just before the item is sent, nothing has
  failed, and the queue chooses again.
- What was in the queue before you changed the settings keeps to what was decided then. To have
  the queue choose for it, take it out and queue it again. Only the `max_difficulty` of this computer
  counts at once, and so does the difficulty of the item: one that has become too hard for this
  computer goes to another machine, and one that no longer is starts here, if there was no other
  reason to choose. If you end the sharing, what the queue was to choose for starts on this computer.

### How an item starts there

- It always has a worktree of its own, whatever `workspace_mode` says there, and begins at the
  commit that the main machine names, also where the branch `main` of that clone [is
  older](#the-base-branch-on-every-machine). In the end the agent merges `hub/main`, which is
  what has come from the main machine.
- Several items start at the same time, each in its own tab. One whose setup is slow or fails does
  not hold up the others, and the WIP limit there does not either.
- The Definition of Done, the time limit of its checks, the language and the setup command come
  from the main machine. Only `[agent_args]`, `[extra_agent_args]`, a custom brief and [how many
  items it checks at a time](review-and-merge.md#check-queue) are those of the computer itself.
- If its arguments [depend on the difficulty](working-with-agents.md#extra-agent-args), that of
  the item on the main machine counts. The computer looks it up in the newest copy of the board
  before it starts the agent, which takes up to three seconds. If the main machine does not
  answer in that time, the last copy counts, and an item that is not in there is medium.
- If the setup has to be another one there, put it into the
  [configuration](configuration.md) of that computer, under either name of the board (see
  [Settings for one board](configuration.md#settings-for-one-board)). It then replaces that of the
  main machine. A setup for all boards there does not:

  ```toml
  [boards.demo.worktree]
  setup = "pnpm install --offline"
  ```

- The agent uses the same commands as always. `item show`, `item check`, `item block`, `item
  unblock`, `item steps` and `item move KEY review` work on the item as that computer has it, as
  long as they come from the pane of the agent or its worktree. A pane counts only in the Herdr
  session in which the item's agent was started: every session numbers its panes from `w1:p1`.
  Everybody else there sees the copy, and can only change the item on the main machine.

### Earlier work on another machine

If somebody has already done [a part of the item](working-with-agents.md#earlier-work), all of it
goes along: the commits on its branch, and the changes that are not committed. The agent there finds
the same commits and the same changes, still uncommitted, and its brief says to go on with them. The
command says so, and the history has the commit:

```console
$ herdr-scrum item start S-12 --on mini
dispatched S-12 to mini; it stays Ready until its agent has started there
agent:     claude
earlier:   S-12 goes on with the commits and the uncommitted changes on scrum/demo/s-12
...
```

- **The worktree on the main machine stays as it is.** Its changes are also kept at
  `refs/scrum/outgoing/s-12` until the item is merged. When the work comes back from the other
  machine, it takes the place of those changes. If you have changed anything else there meanwhile,
  the [report has to wait](#what-another-machine-has-finished).
- **What the other machine already has of the item is not lost.** If its branch or its worktree
  there has anything that the main machine did not send, that is kept at a reference such as
  `refs/scrum/kept/s-12-0b0e5c1a` first. The history of the item on that computer and the brief name
  it. It stays until you delete it there, with `git update-ref -d` and its name.
- Files that Git ignores do not go along. If one is in the way there, nothing is overwritten: the
  item does not start, and you hear which file it is.
- **The other machine has to know about this.** With an older version of herdr-scrum there, the item
  does not start, and you hear that it has to be updated. Items that nobody has worked on still
  start.

### When it does not start

The conditions are those of a start on the main machine. In addition, the other machine has to be
online and to have joined the board; otherwise nothing is sent, and the command says so right
away. With [`--queue`](#queue-items-for-other-machines) it only has to have joined. After that,
the item stays Ready, it is [your turn](board.md#your-turn), and you are [told
once](facilitator-and-notifications.md#notifications) why, if

- nobody at `mini` picks it up within two minutes. It is taken back then, so that no agent
  starts hours later;
- `mini` cannot start the agent: the Herdr session is not open, the setup has failed, with the end
  of its output, or the start was interrupted, for example because the computer was switched off.
  An agent that was only half started is closed there. Nothing starts while an earlier agent of the
  item is in another Herdr session there that does not answer: the steps keep trying to close it
  for ten minutes after the first failure, so that a busy computer can answer, and then tell the
  main machine why the item did not start. An error that waiting will not mend is reported at once.
  An agent that is not certain to have stopped is left as it is: close its pane yourself then;
- the herdr-scrum at `mini` is too old for what it was sent. Update it there;
- the hub refuses it, or the commits cannot be sent;
- the hub has lost the commits before `mini` got them, which it only keeps for a limited time.

Nothing is tried again by itself, neither here nor there. Start the item once more when you have
seen to the cause, or start it on another machine with `--on`. Only if the clone at `mini` turns
out to lack commits that the work builds on, they are sent once more without you.

If you start an item there again, the new start counts. An earlier agent of the item is closed
there, also in another Herdr session. The next one goes on with [what the main machine has of the
item](#earlier-work-on-another-machine), or, if that has nothing, with what is in the worktree there.

### Unfinished work is saved here

While an agent works on another machine, the main machine gets how far it has come every few
minutes: the commits, what is not committed yet, and new files. If that machine goes away in the
middle of the work, [take the item back](#take-an-item-back) and go on from there. The details
and `item show` say from when it is:

```console
  progress:    saved as of 14:05, with what was not committed
```

On the copy of the board at another machine, the details and `item show` leave that line out:
only the Main Machine has the Saved Progress.

- Something is sent only if there are changes, and at most every two minutes.
- **The agent does not notice.** Its branch, its files and what it has staged stay as they are,
  and no Git hook runs.
- **Files that Git ignores are never sent.** All others go through the hub, which can read them.
  So a file with passwords has to be in `.gitignore`.
- The main machine keeps the newest state only, apart from the branch of the item, at
  `refs/scrum/saved/s-12`. Nothing is reviewed or merged from there: the [Completion
  Report](review-and-merge.md#completion-report) brings everything itself. After the report, and
  once the item is Done or cancelled, this is deleted.
- **No more than 16 MB** are sent at a time. If it is more, what is not committed is left out, and
  the details say that it is only on the other machine. If the commits alone are larger, the main
  machine keeps what it has. `hub status` on the other machine says why.
- If herdr-scrum on the main machine is too old for this, nothing is saved. Everything else goes
  on as before.

## What another machine has finished

An agent on another machine hands in its work like one here, with a [Completion
Report](review-and-merge.md#completion-report):

```bash
herdr-scrum --board my-repo item move S-12 review --summary "Added a retry; tests pass"
```

Everything has to be committed, as in every worktree. The summary, the commits, the results of
the checks and the [follow-ups](review-and-merge.md#follow-ups) then go to the main machine in
one [message](#messages-between-machines). The agent can end after that, also while the hub is
out of reach.

On the main machine, a tab in Herdr brings the commits to the branch of the item, in a worktree
that is [prepared](working-with-agents.md#prepare-a-worktree) like that of a new agent. Then the
item is in Review, and all that follows is as if its agent had worked here.

- Several reports do not wait for each other. Merges still go [one at a
  time](review-and-merge.md#one-merge-at-a-time).
- The item has a worktree and is merged also if the `workspace_mode` of the board is `shared`
  or `per-item`.
- Checks that have passed on the other machine [count here as
  well](review-and-merge.md#checks-of-another-machine).

**When it has to wait.** If Herdr does not run on the main machine, for example, or the worktree
there has changes that are not committed, or the branch is in [a checkout of your
own](working-with-agents.md#checkout-of-your-own), the item stays where it is. The details and `item
show` say why, you are [told once](facilitator-and-notifications.md#notifications), and the main
machine tries again by itself, at least every minute or two. To try at once:

```bash
herdr-scrum item take-in S-12
```

**When the worktree cannot be prepared**, the item is in Review, but nothing goes on: the card
says `⚠ needs you`, and the details have the end of the output. Correct the cause and run the
same command.

**When it comes too late**, because you have [taken the item back](#take-an-item-back) or given
it out again meanwhile, the report changes nothing. It is in the history of the item, with the
place of its commits, such as `refs/scrum/incoming/s-12-0b0e5c1a`. `git log` and `git merge` take
that like the name of a branch.

### Return an item for Rework

An item in Review goes back to the machine that has worked on it, whoever [returns
it](review-and-merge.md#rework): you with `item rework` or `w`, [Automatic
Review](review-and-merge.md#automatic-review), or a [merge that has
failed](review-and-merge.md#unmerged).

```console
$ herdr-scrum item rework S-12 "The retry has no test."
S-12 is In Progress again; mini gets the reason and goes on with it
```

- The command does not wait for the other machine. If that is offline, the command says so, and
  the reason gets there once it is back.
- If the agent there still runs, it gets the reason as a message. If not, a new one of the same
  kind starts in the same worktree, and its brief has all the reasons so far. `--agent` and
  `--agent-arg` have no effect.
- Commits that only the main machine has on the branch, for example because you have merged the
  base branch into it, go along. The branch there moves to them before the agent goes on. If the
  agent has something that would be lost by that, because it has not committed or not reported
  it, nothing moves: the agent is told to merge them itself, from `refs/scrum/incoming/s-12`.
- After a [merge that has failed](review-and-merge.md#unmerged), the agent gets the reason only
  once the newest commits of the [base branch](#the-base-branch-on-every-machine) are there,
  because it has to merge them first. Usually they are there within seconds.
- If you have [sent that machine away](#take-a-machine-with-you), another one does the Rework. The
  item is Ready again and first in the start queue, and its next agent gets the reason.
- The next report is taken in like the first one. If the agent has rewritten its commits, the
  branch on the main machine follows. If the worktree there has changes that are not committed,
  the report has to wait, as above, and nothing of them is lost.

**If nobody goes on there**, the item is in Review again, it is [your
turn](board.md#your-turn), and you are [told once](facilitator-and-notifications.md#notifications)
why: the agent is Waiting for Approval, for example, the setup has failed, the computer was
switched off in the middle of it, or the hub has lost the commits. Return the item once more when
you have seen to that. Only if the other machine lacks commits that the Rework needs, they are
sent once more without you. If that is not enough, or not possible, it is your turn as well: the
agent does not begin later by itself.

### Write to an agent there

`item prompt` and `p` on the main machine send a message to the agent, wherever it works:

```console
$ herdr-scrum item prompt S-12 "commit first, then go on"
sent to mini, where the agent of S-12 works
```

- The command is done as soon as the message is on record here. If the other machine is
  offline, it says for how long, and the message gets there once that is back:
  `sent to mini, which has been offline for 3h 20m; the agent of S-12 gets it once that machine
  is back`. If this computer does not reach the hub itself, the message waits here.
- Several messages arrive in the order in which you have written them, and each of them once.
- It is refused if the agent there has not started yet, and once the dispatch is over.

A message cannot be handed over while the agent waits for an approval, after it has exited, or
without an open Herdr session there. The other machine then reports that and does not try again.
The history of the item has the reason and how the message began, and you are notified if
[notifications](facilitator-and-notifications.md#notifications) are on:

```text
S-12: not delivered by mini, the agent is Waiting for Approval: commit first, then go on
```

If the board is open, it says so as well, and `p` on the item brings the text back, so that you
can send it again. `maybe not delivered` means that the other machine was interrupted in the
middle of it. Look there before you send it again, because the agent may have it.

### Look at the work there

- **The agent.** `item focus` and `f` have that machine [show it in
  Herdr](#go-to-an-agent-on-another-machine).
- **The changes.** The commits come to the main machine with the [Completion
  Report](review-and-merge.md#completion-report). From then on `D` [shows
  them](review-and-merge.md#looking-at-the-changes) as for any other item. Until then it says on
  which machine the code is. Git shows what [is saved here](#unfinished-work-is-saved-here), for
  example with `git diff main...refs/scrum/saved/s-12`.

### Go to an agent on another machine

`f` on the board and `item focus` also reach an agent on another machine. This computer asks that
machine, whose Herdr then moves its focus to the agent. What is left for you is to select the
machine in Herdr's sidebar:

```text
$ herdr-scrum item focus S-12
asking mini to show the agent of S-12…
mini shows the agent of S-12 now; select that machine in the sidebar of Herdr
```

- **It works from everywhere.** From the main machine you get to the agents on the others, and
  from a [joined board](#open-a-board-on-another-machine) to those on the main machine and on a
  third one. While a review or a merge goes on, you get to that agent, as on the main machine.
- **The name** is that of the machine in `hub status`. In the sidebar it has the name that you have
  given it in Herdr, which may be another one.
- **Only the focus moves.** The agent gets no input, and neither the item nor its history changes.
- **It usually takes a second or two**, and the board goes on meanwhile. The machine that is asked
  needs a [live connection](facilitator-and-notifications.md#live-connection) for that. Without
  one, it looks for messages only once a minute, which is too late most of the time.
- **It never happens later.** The other machine has 30 seconds. After that the request has no
  effect any more, so the focus does not move while you do something else there.

If nothing moves, the message says on which machine the agent is, and why:

- That machine is offline, or no Herdr session is open there.
- The agent has exited, or has not started yet.
- The herdr-scrum there is too old. Update it. Until then, run the command from the message there,
  such as `herdr agent focus scrum-demo-s-12`.
- On a joined board, the main machine passes on what is for a third one. So it has to be online,
  and up to date, as well.
- `no answer came` means that the other machine has got the request and may have moved its focus.
  Look there.

### When the item is finished

Once the item is Done or cancelled on the main machine, the other one cleans up by itself, as
soon as it hears of that: it ends the agent, removes the worktree and deletes the branch.

What the main machine does not have stays there: a worktree with changes that are not committed,
and a branch with commits that were not reported. A checkout of the branch that [the board has not
created](review-and-merge.md#own-worktree) stays as well. The history of the item on that computer says
what has stayed and why, and you are told there if
[notifications](facilitator-and-notifications.md#notifications) are on.

If you leave the board or end the connection before that, or the agent could not be stopped there
before, `boards leave` and `hub disconnect` clean up the item first, as described under
**Before you end the connection** below.

## Take an item back

An item that another machine works on can come back at any time, also while that machine is
offline:

```bash
herdr-scrum item take-back S-12
```

On the board, select the item and press `M`. The board first says whether the machine is
online, whether the agent there is at work, how far its work [is saved
here](#unfinished-work-is-saved-here) and where the rest stays. Press `y`, or click or tap
**Take back**.

- **The item is Ready at once**, and not assigned any more. You can start it here or on another
  machine. This also goes for an item in Review; if its result is good, accept it instead. While
  a reviewer or a finalizer works on it, cancel that first.
- **The other machine stops the agent** once it hears of this. That takes seconds with the
  [live connection](facilitator-and-notifications.md#live-connection), and a minute or two
  without it. If it is offline, it does so when it is back. What the agent has left in the
  background [ends as well](working-with-agents.md#programs-that-an-agent-leaves-running); the
  history of the item on that computer says what that was. What the agent reports until then has
  no effect.
- **The commits that are saved here go on the branch of the item**, such as `scrum/demo/s-12`.
  What was not committed stays at `refs/scrum/saved/s-12`, on top of that branch. If the branch
  here has commits that are not part of that work, it stays as it is, and the history of the item
  says where the work is.
- **A machine that is online sends the rest** as soon as its agent is stopped, also what is not
  committed, and the same happens with that. Nothing waits for it, unless you [send the machine
  away](#take-a-machine-with-you). If you start the item before it is here, it has no effect any
  more. A machine that is offline is not asked for it later.
- **The next agent [goes on with all of that](working-with-agents.md#earlier-work)**, here or on
  [any machine](#earlier-work-on-another-machine). If nothing was saved or reported, the item
  starts as the settings of the board say.
- **Everything stays on the other machine as well**: the branch, the worktree and what is not
  committed in it. The command and the board name the branch. If you start the item there again
  and that machine has more than what is here, that is kept next to it.
- When you [close or cancel a sprint](sprints.md#timebox-scope-and-flow), its unfinished items are
  taken back as well. Moving an item to Ready or Backlog by hand does not take it back, and is
  refused.

**Before you end the connection.** On the main machine, `boards unshare`, `hub revoke` and
`hub disconnect` are refused while items are at another machine, because they would wait for a
report that never comes. So are `boards leave` and `hub disconnect` on that machine. The commands
list the items, and what to run for them. For `hub revoke`, only those at the machine that you
remove count.

An item that was taken back, or that is Done or cancelled at the main machine, can still have its
agent at work on the other machine, because Herdr did not answer there when it was to be stopped,
or the cleanup of finished items has not run yet. `boards leave` and `hub disconnect` stop the
agents and clean up before they go on. For an item that is Done or cancelled, the cleanup is what
the background step would do: it removes the worktree and deletes the branch, and what only this
computer has stays and is named by the command (a worktree with changes that are not committed,
with its branch, and a branch with commits that were not reported). If one agent cannot be
stopped, or another `hub clean-up` is still cleaning up after one of these items, they are
refused, and say which item it is and why. The connection, the board and all items stay as they
are then, but the agents that could be stopped have ended. Run the command again once Herdr
answers or the cleanup has finished. If Herdr answers but cannot close the pane of the agent,
close it yourself first. For `boards leave`, only the items of that board count. Both commands
first wait up to ten seconds for messages that are just arriving, and say so if that takes longer:
run them again then.

If the main machine or the hub is gone for good, nobody can take the items back. Then run
`herdr-scrum hub disconnect --force` on the other machine: it stops the agents of these items and
keeps their branches, and it cleans up items that are Done or cancelled there as far as it can.
It disconnects even if an agent cannot be stopped, and warns about each item whose agent may
still be at work, naming the worktree and branch that stay behind. Nobody stops them after that,
so close their panes yourself.

## Take a machine with you

Before you take a computer along, or need it for something else, say so on the main machine:

```bash
herdr-scrum hub away macbook-pro
```

The command first lists the items that go on elsewhere, and how much of each is saved here. Then it
asks. Without a terminal it needs `--yes`.

- **What is In Progress, Blocked or about to start there** is [taken
  back](#take-an-item-back) and goes before all others in the start queue, which [chooses the
  machine](#let-the-queue-choose-the-machine), whatever your settings say. The agent there is
  stopped. The next one, of the same kind, goes on from the [saved
  progress](#unfinished-work-is-saved-here), including what was not committed. If the machine is
  online, the item first waits for the last of that, for two minutes at most; while it waits,
  the place that it has in the queue stays kept for it, and an item queued later waits for room
  instead of taking that place. Once the wait is over, the queue goes on as usual. If nothing was
  saved, the work begins anew.
- **What is in Review** stays, because its commits are here. If it is returned for Rework while the
  machine is away, another machine does that and gets the reason.
- **What you assigned to it and is still in the start queue** waits until it is back. The command
  lists these items. Assign them to another machine if you do not want to wait.
- **What no other machine takes** stays and is finished there, and so does its Rework. That is an
  item which is [harder](#which-machines-get-new-items) than all others allow, or for which there is
  no other machine. The command says which items these are, and why. As soon as another machine
  takes such an item, for example because you have raised its `max_difficulty`, it goes on there.
- **Nothing new gets there.** The queue passes it over, and you cannot assign an item to it.

`hub away macbook-pro --keep` only does the last of these: what the machine is at work on is
finished there, and also comes back there for Rework.

When it is back:

```bash
herdr-scrum hub back macbook-pro
```

What was handed over stays where it is now. On the board, select the machine in the list of `M` and
press `Ctrl-O` for both. `Ctrl-O` also works in the question that `M` asks about an item at another
machine. The list, `hub status` and its `--json` say since when a machine is away.

The history of each item says from which machine to which it went, and from when the work is that it
goes on with. With `[notifications] enabled` you are told once. If uncommitted changes were too
large to send, both say that these are only on the first machine. That machine keeps its worktrees
and branches in any case, and what its agents report later has no effect.

### Say it on the machine itself

You can also say it on the computer that you take along, without a name:

```console
$ herdr-scrum hub away
These go on at another machine, which mac chooses if any can take them. Their agents here are stopped, and all that they have done is sent there first:
  S-12
macbook-pro gets no new items until it is back.
Send macbook-pro away? [y/N] y
waiting for mac, for two minutes at most
S-12: handed over to mac
handed over, with all that was done here: S-12
macbook-pro is away and can be disconnected now; `herdr-scrum hub back` here says that it is back
```

It tells the main machine of every board that this computer has joined, and that does the same as
above. The command says that you can disconnect only once every unfinished item was taken back and
the hub has the last of the work.

- **It waits for two minutes at most**, and not at all for a main machine that is offline. One that
  has just lost its connection counts as online for up to two and a half minutes, so the command
  waits for it, and then says since when it has not been heard of. The newest state of the work
  goes to the hub in any case. Then the command names each item that was
  not handed over, why, as of when its work is saved, and what it means to disconnect now. It ends
  with an error, and you can run it again.
- **A main machine that was offline** hands the items over as soon as it is there, from what is
  saved. This computer may be gone by then.
- **What no other machine takes** counts as not handed over. The main machine does not say why it
  leaves an item here, so the command waits the full two minutes. `hub away macbook-pro` over there
  gives the reason.
- **A main machine with an older version** does not know what the message means and hands nothing
  over. The command says so. Update herdr-scrum there first.
- `--keep` and `--yes` do the same as on the main machine.

`herdr-scrum hub back` without a name says that this computer is back. Until then it gets no new
items, and `hub status` on it says since when.

On a computer that is only a main machine, both are refused and change nothing: its boards can only
be changed there, so everything stands still while it is gone.

### When a machine is offline for too long

By default the items of a machine that is offline [wait for it](#while-a-machine-is-offline). For a
laptop that you may close at any time, set after how many minutes offline the others go on:

```toml
[machines.macbook-pro]
hand_over_after_mins = 20
```

- This only moves items for which the queue chose that machine. An item that you assigned to it
  yourself stays, and the notification names it. `hub away` hands those over as well.
- A closed laptop that wakes up for a moment is not back. The minutes go on, and the queue does not
  choose it, until it has been online for five minutes without a break. In the meantime `hub status`
  and the list of `M` say `back since`, and that the queue does not choose it yet.
- After the hub or this computer was down, all machines seem to have been offline for long. So
  nothing is handed over until this computer has seen for two minutes that the machine is gone.
- An item that no other machine takes stays where it is, for example because it is too hard for
  them. The notification names it as well.
- A machine that you sent away with `--keep` keeps its items.

## Remove a machine

[Take back](#take-an-item-back) the items that are at the machine first.

On the first machine, `hub revoke` has the hub accept nothing any more from another one:

```bash
herdr-scrum hub revoke mini
```

On any machine, `hub disconnect` deletes its token and its key, and removes the live
connection. The background timer stays. The boards of other machines are not shown here any
more. It does not tell the hub, which goes on listing the machine until you revoke it:

```bash
herdr-scrum hub disconnect
```

## The token and the key

Both are only in the file `hub.json` in the state directory, next to the database, and only
your user can read it. They are not in the database, in backups, in logs or in any output.
A backup of a board does not contain the connection either.

The hub needs an `https` address with a certificate that browsers accept. `http` only works
for a hub on the same computer, because the token would cross the network unencrypted.

## Behind a proxy

In a terminal, herdr-scrum uses the proxy that your shell names in `ALL_PROXY`, `HTTPS_PROXY`
or `HTTP_PROXY`, also a SOCKS one. It connects directly to what `NO_PROXY` lists. A proxy may
not be able to reach a hub in a network of your own, such as Tailscale. Then add the hub there:

```bash
export NO_PROXY="$NO_PROXY,.ts.net"
```

The background timer and the live connection connect directly, because launchd or systemd
starts them without the variables of your shell.

## When something is wrong

`herdr-scrum doctor` and `herdr-scrum hub status` ask the hub and say what is wrong:

| What they say | What to do |
|---|---|
| The hub cannot be reached, or did not answer in time | Check the network, and whether the hub runs. If your shell uses a [proxy](#behind-a-proxy), check that it runs and reaches the hub. This computer tries again by itself, at least every minute. |
| The certificate of the hub is not valid | Renew it, or correct the clock of this computer. |
| The hub does not accept this computer any more | It was revoked. Get a new code and run `hub connect` again. |
| The hub refuses a request for good, or what answers is not a hub for herdr-scrum | Check the address in the connection code, and whether the hub and herdr-scrum are up to date. If the hub no longer accepts this computer, get a new connection code and run `hub connect` again. This computer stops asking; `hub connect` or `hub status` tries again, and an update of herdr-scrum tries once more. If the hub still refuses, it stays stopped until the next update. |
| herdr-scrum or the hub is too old | Update the one that is named, then run `hub status`. |
| The clock differs from that of the hub by more than 5 minutes | Have both computers set their time automatically. |
| A message is not signed with the key of your machines | If the machine that is named was invited by an earlier first machine, revoke it and invite it again. If not, somebody has changed the message in the hub: find out who can get at it. |
| A machine does not understand a message | Update herdr-scrum on both computers. |
| The hub has refused a message, or a file that came with one is damaged or lost | Update the hub and herdr-scrum. The text names the item that the message is about. A damaged file is downloaded again after 1 minute, then with a pause that doubles each time, up to 1 hour; once it is whole, the message is handled as usual. |
| Unfinished work was not sent, or not saved | The text says why. If a large file is the reason and does not belong into the repository, add it to `.gitignore`. |
| The live connection does not run | Run `herdr-scrum watch install`. Until then, changes arrive once a minute. |
| The signature of a copy is wrong | As for a message that is not signed with the key of your machines. |
| The hub does not show a board to this computer any more | It is not shared any more, or was shared anew. Run `boards join` again, or `boards leave`. |

- A hub that does not answer never holds up your boards: the background timer syncs them
  first, and then gives the hub 5 seconds. If there are files that belong to
  [messages](#messages-between-machines), they get about 20 more, and copies of [shared
  boards](#share-a-board) up to a minute in each direction. The rest follows a minute later.
  If the live connection is asking the hub just then, the timer waits for that instead, but no
  longer than 10 seconds.
- When only you can solve it, because the machine was revoked, a version is too old, the hub
  refuses the request for good or what answers is not a hub, this computer stops asking and
  [tells you once](facilitator-and-notifications.md#notifications). It goes on after `hub
  connect` or `hub status`; an update of herdr-scrum tries once more, and if the hub still
  refuses, it stays stopped until the next update. A revoked connection needs a new connection
  code. When the hub refuses only the [event stream](facilitator-and-notifications.md#live-connection),
  the live connection tries it again later; that page says more.
