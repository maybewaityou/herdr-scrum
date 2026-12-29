# Items that a human has queued start by themselves

On 2026-12-27 the human decided that an item may start with nobody in between, if they have queued it before. They choose which items are to be done, and the **Board** starts each of them once everything it depends on is Done and In Progress has room. Until then it waits in the **Start Queue**. What [ADR 0002](0002-automation-between-start-and-acceptance.md) and [ADR 0003](0003-an-approval-can-accept-and-merge.md) reject still holds: the program never picks an item itself.

An item that depends on another one could only be started once that was Done, and somebody had to come back for it. With **Automatic Acceptance** an item is often Done while nobody is there, and everything behind it stood still although the human knew all along what was to come next. Starting everything at once was no way out either: many agents and their test suites on one computer slow each other down.

These rules belong to it:

- **Queueing is the human's decision, and the only way in.** An item that nobody has queued is never started, whatever its rank and however much room there is.
- **Two things hold an item back**: open dependencies, and `[wip_limits] in_progress` items in progress already. Without that limit only the dependencies count. The first in the queue starts first, but one that waits for a dependency lets later ones pass, because it could not use the place. [ADR 0005](0005-machines-share-a-board-through-a-hub.md) says what holds back an item that another **Machine** is to work on, and which Machine an item gets if the human leaves that to the queue.
- **Only Ready items wait.** An item that changes its status, is archived or is taken out by a human leaves the queue. The decision was about the item as it was.
- **Nothing is tried twice.** If the **Preparation** fails, if the agent does not start, or if it is **Waiting for Approval** before it takes its brief, the item stays Ready, leaves the queue and becomes **Your Turn**. The human is told once and why. The items behind it go on. A Machine that the queue chose is no exception: the item is not given to the next one.
- **A cancelled dependency is no finished one.** What waited for it leaves the queue in the same way. It was queued on the assumption that the other item's work would be there. That differs from a plain start, for which Done and Cancelled are alike: there a human looks at the item at that moment.
- **The queue is in the database, and no process watches over it**, as for the **Merge Queue**. Whatever makes room starts the next item, in a Herdr tab of its own, and otherwise the next sync does. A claim in the database lets only one process start an item.
- **One worktree of a repository is created at a time**, also by different processes and by plain starts. `git worktree add` reads the data of every other worktree and can fail when it meets one that is half created. In ten rounds of four simultaneous starts, that happened once. A human would just start the item again, but in the queue it would have lost its place for nothing.

The price is that agents begin while nobody watches. They use up tokens, and an item whose description has become wrong in the meantime is worked on as it stands. The agent gets the item as it is when it starts, so correcting it while it waits is enough. Two more limits apply: a queued item goes no further than any other, to Review and as far as the settings of the board take it from there, and the queue ends with what the human has put into it.

## Considered Options

- **Start the next Ready item whenever there is room**: still rejected. What to work on next is the Product Owner's decision. A Ready item is one that could be done, not one that has been asked for.
- **Start whatever depends on an item that is Done**: rejected for the same reason. A dependency says what has to come first, not that the rest is wanted now.
- **Have `item start` queue by itself what cannot start**: rejected. A command that has always refused would do something else, and scripts and agents that rely on the refusal would not notice. On the board `s` queues, because its dialog says before the confirmation what will wait and for what.
- **Try again after a failure**: rejected. A setup that fails or an agent with a question needs the human, and every further attempt would cost minutes and hide that.
- **Try the next Machine after a failure**, if the queue chose the first: rejected as well. A setup that fails or an agent with a question is as likely on the next one. In the end the item would have failed everywhere, and the human would hear of it last. Nothing has failed as long as nothing was dispatched, though: if a Machine goes **Offline** or gets full just before that, the queue chooses again.
- **Keep the place of an item that waits for a dependency**: rejected. One long item would leave the computer idle although others could start.
- **Order the queue by rank or priority**: rejected. The human sees one order when they queue the items, and moving a card would change it without a word.
- **A limit of its own for the queue**: rejected. `[wip_limits] in_progress` says how much is to be in progress at a time. A second number for the same thing would only raise the question which one counts.
- **Let one process work off the queue**: rejected, as for Automatic Review and the Merge Queue. It would have to survive closed tabs, restarts and updates of the plugin.

## Consequences

- `[wip_limits] in_progress` stays a warning for a move, a plain start and an unblock, and never blocks them. For another Machine it counts what is on its way there as well, and a batch warns once for each Machine. Only the queue keeps to it, and items that were started past it count for the queue as well. On the Machine that an item was dispatched to, unblocking it does not warn: its Main Machine keeps the count.
- An item is claimed before its worktree is prepared, which can take minutes. It counts as in progress from then on, so the limit holds although its status is still Ready.
- What an item depends on has been merged by the time it is Done. The worktree is created after that, so the work is in it.
- An agent on this computer starts in the Herdr session in which its item was queued. While that session exists but does not sync, the item's place is kept for two minutes and then goes to the next one. If the session has ended, another one starts the item. If the queue chooses the Machine of that item, it passes over this computer after those two minutes, and while no Herdr session here can be reached.
- A process that is killed while it starts an agent leaves an item that says so and is **Your Turn**, as after any other failure.
- Backups do not contain the queue. It belongs to a computer and its Herdr sessions.
