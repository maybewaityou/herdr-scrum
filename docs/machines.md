# Several machines

[← README](../README.md) · **English** | [简体中文](machines.zh-CN.md)

You can connect your computers to each other through a small service that you run
yourself, the hub. It is the project `herdr-scrum-hub`, whose README says how to run it.

This shows which of your machines are online, and makes sure that items are only
[assigned](commands.md#machines) to machines that exist. You can also [share a
board](#share-a-board) and [open it on the others](#open-a-board-on-another-machine), where it
follows every change. A board that you do not share never leaves its computer. Without a hub
everything works as before, and herdr-scrum sends no requests.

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

## Connect the first machine

1. On the web page of the hub, register the first machine. That gives you a connection
   code, which starts with `hsc1.`.
2. On that computer, run this and paste the code:

   ```bash
   herdr-scrum hub connect -
   ```

3. Then run this, also if you have installed the background timer before:

   ```bash
   herdr-scrum watch install
   ```

   The [background timer](facilitator-and-notifications.md#background-timer) tells the hub
   every minute that this computer is there; without it, the others see it as offline. The
   [live connection](facilitator-and-notifications.md#live-connection), which comes with it
   once there is a hub, brings changes here within seconds.

`hub connect CODE` works as well, but leaves the code in the history of your shell. With
`-` it is read from the standard input, also from a pipe such as `pbpaste |`.

The first machine makes the key with which your machines will sign what they send each
other. Only this machine can add and remove others. If you lose it, register another first
machine on the web page; the hub then no longer accepts the old one. The new one has another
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
    mac   macos-aarch64  0.4.0  this computer
    mini  macos-aarch64  0.4.0  offline 12m
    vps   -              -      not connected yet
```

- A machine is offline when the hub has not heard from it for two and a half minutes. Its
  agents may still be at work.
- `hub status` asks the hub at that moment. The board shows what this computer heard last.
  That is at most seconds old with the live connection, and a minute with only the background
  timer. After two and a half minutes without news it shows `unknown`.
- `live connection` says since when this computer is connected (`on`) or not (`down`), or
  that nothing keeps it connected (`off`). The line below it has the last problem, which may
  be over.
- `messages` says whether the hub has all [messages](#messages-between-machines) from here.
- `--json` has the same for programs. Neither shows the token or the key.

## Assign items

Once this computer is connected, an item can only be assigned to a machine that the hub
knows, in the CLI, on the board and in a plan.

- `M` on the board lists all your machines, and says which are online.
- An item that is assigned to this computer can be started here, as if it were not assigned.
- Items that were assigned to another name before keep it. They are marked `not registered`
  on the card, in the details, in `item show` and in `item list`. So are the items of a
  machine that you revoke.

### While a machine is offline

An item that is In Progress or Blocked on a machine that is offline says so on its card, and
for how long: `▣ mini · offline 5m`. After 30 minutes the status line names the machine and
these items too, as in `mini offline 42m: S-12, S-14`, and the
[Facilitator](facilitator-and-notifications.md#facilitator), if it is on, tells you once. The
board stops saying so within seconds after the machine is back.

- Nothing else changes. The items keep their status and their machine, they count for its
  [limit](sprints.md#capacity-and-wip-limits) as before, and it is not your turn because of
  that.
- While this computer does not reach the hub itself, it does not know which machines are
  offline. After two and a half minutes it shows and reports none.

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
history, comments, reports, reviews and sprints, and the paths of its repository and
worktrees. It has nothing of your other boards, no files of the repository, and none of the
tokens with which reviewers and finalizers answer. The copy is signed, so that a machine
notices if somebody has changed it, but it is not encrypted: whoever runs the hub can read
it.

**When it is sent.** Only while another machine has the board open, and only if the board
has changed since the last copy. The [live
connection](facilitator-and-notifications.md#live-connection) sends a change within seconds,
with at least two seconds between two copies. Without it, the background timer does so once a
minute. The board and the commands never wait for that.

**When it does not get through.** The header says `shared, copy failed`, and `hub status`
says why:

```console
  shared boards:
    demo  last copy 12m ago
          WARNING 40s ago: the hub did not answer in time; check the network and whether the hub runs
```

This computer tries again by itself, and only sends the parts of a copy that are still
missing.

**When you no longer want it.** `boards unshare` has the hub delete its copy. If the hub does
not answer, the board stays shared, and the command says so. Do this before you [delete the
board](commands.md#delete-a-board), which is refused otherwise, and before `hub disconnect`:
that only ends it on this computer, and the hub keeps the copy until you revoke the machine.

## Messages between machines

What one machine has to tell another about a shared board goes through the hub as a message.
This happens by itself, and no command waits for it.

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
- It is also refused if this repository already has items on this computer, because you would
  not see them any more. The command says how many there are and how to make room: archive or
  delete that board, or move the items to another one.
- `boards leave` deletes the copy and brings back what was there before.

**What you can do there.** Look at everything: the details, history, filter, swimlanes, reports
and charts. Each key and command that would change something is refused and says on which
machine to do it. Commands that only read, such as `item list`, `item show`, `standup` and
`report`, read the copy, and say on the standard error from when it is.

**What does not happen there.** The agents, reviews, merges and queues, the end of the sprint,
notifications, reminders and backups are up to the main machine alone. Keys, language, colours
and WIP limits are those of the computer that you are looking at.

**How new it is.** While the board is open, a change on the main machine appears within seconds.
What you have selected and opened stays as it is. The time in the header is that of the last
change, so on a quiet board it may be hours ago although all is well. For this, both computers
need the [live connection](facilitator-and-notifications.md#live-connection). With only the
background timer, a change takes a minute or two. If this computer runs neither, the header says
`not updated`. In both cases the status line says what to run.

**When nothing new arrives.** The board goes on showing the last copy, and says from when it
is. If the main machine is offline, or the hub is out of reach, it catches up by itself later. A
copy that is damaged, that is older than the one here or that the main machine has not signed is
not used.

**With different versions.** A copy from an older herdr-scrum can be opened, which changes nothing
on the main machine. One from a newer version cannot: the board names both versions, and goes on
once you have [updated](updating.md) this computer.

## Take an item back

An item that another machine works on can come back at any time, also while that machine is
offline:

```bash
herdr-scrum item take-back S-12
```

On the board, select the item and press `M`. The board first says whether the machine is
online, whether the agent there is at work and where its commits stay.

- **The item is Ready at once**, and not assigned any more. You can start it here or on another
  machine. This also goes for an item in Review; if its result is good, accept it instead. While
  a reviewer or a finalizer works on it, cancel that first.
- **The other machine stops the agent** once it hears of this. That takes seconds with the
  [live connection](facilitator-and-notifications.md#live-connection), and a minute or two
  without it. If it is offline, it does so when it is back. What the agent reports until then has
  no effect.
- **Commits that have not come back stay there**, on the branch of the item, such as
  `scrum/demo/s-12`, with its worktree and what is not committed in it. The command and the board
  name the branch.
- If commits have come back before, for example with a report, the next agent goes on with them:
  it starts in a worktree on the same branch. If not, the item starts as the settings of the
  board say.
- When you [close or cancel a sprint](sprints.md#timebox-scope-and-flow), its unfinished items are
  taken back as well. Moving an item to Ready or Backlog by hand does not take it back, and is
  refused.

**Before you end the connection.** On the main machine, `boards unshare`, `hub revoke` and
`hub disconnect` are refused while items are at another machine, because they would wait for a
report that never comes. So are `boards leave` and `hub disconnect` on that machine. The commands
list the items, and what to run for them. For `hub revoke`, only those at the machine that you
remove count.

If the main machine or the hub is gone for good, nobody can take the items back. Then run
`herdr-scrum hub disconnect --force` on the other machine: it stops the agents of these items and
keeps their branches.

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

## When something is wrong

`herdr-scrum doctor` and `herdr-scrum hub status` ask the hub and say what is wrong:

| What they say | What to do |
|---|---|
| The hub cannot be reached, or did not answer in time | Check the network, and whether the hub runs. This computer tries again by itself, at least every minute. |
| The certificate of the hub is not valid | Renew it, or correct the clock of this computer. |
| The hub does not accept this computer any more | It was revoked. Get a new code and run `hub connect` again. |
| herdr-scrum or the hub is too old | Update the one that is named, then run `hub status`. |
| The clock differs from that of the hub by more than 5 minutes | Have both computers set their time automatically. |
| A message is not signed with the key of your machines | If the machine that is named was invited by an earlier first machine, revoke it and invite it again. If not, somebody has changed the message in the hub: find out who can get at it. |
| A machine does not understand a message | Update herdr-scrum on both computers. |
| The hub has refused a message, or a file that came with one is damaged or lost | Update the hub and herdr-scrum. The text names the item that the message is about. |
| The live connection does not run | Run `herdr-scrum watch install`. Until then, changes arrive once a minute. |
| The signature of a copy is wrong | As for a message that is not signed with the key of your machines. |
| The hub does not show a board to this computer any more | It is not shared any more, or was shared anew. Run `boards join` again, or `boards leave`. |

- A hub that does not answer never holds up your boards: the background timer syncs them
  first, and then gives the hub 5 seconds. If there are files that belong to
  [messages](#messages-between-machines), they get about 20 more, and copies of [shared
  boards](#share-a-board) up to a minute in each direction. The rest follows a minute later.
  If the live connection is asking the hub just then, the timer waits for that instead, but no
  longer than 10 seconds.
- When only you can solve it, because the machine was revoked or a version is too old, this
  computer stops asking and [tells you once](facilitator-and-notifications.md#notifications).
  It goes on after `hub connect`, `hub status` or an update has helped.
