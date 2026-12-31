# A Reviewer's approval can accept and merge an item

On 2026-12-27 the human decided that an item approved by a **Reviewer** may go to Done, and into its **Base Branch**, with nobody in between. A **Board** with both `review.auto` and `review.auto_done` runs **Automatic Review** and then **Automatic Acceptance**: the step a human takes with `d`, with the same Definition of Done checks and **Finalizer**. This supersedes the part of [ADR 0002](0002-automation-between-start-and-acceptance.md) that rejected accepting whatever the Reviewer approves. The rest of it stands, and starting the next Ready item is still up to the human.

When an item is approved, its checks have run, an independent agent has judged every **Acceptance Criterion**, and the Finalizer still tests the work together with its Base Branch. A human who only confirms that adds a wait and no judgement, and every item that depends on this one waits as well.

The Finalizer leaves that test out in one case, which the human agreed to on the same day: every check of the Definition of Done has passed on the item's commit, and merging the Base Branch into it brings in nothing new. What enters the Base Branch then is the very commit that was checked, so another run could only repeat a known result. For the same reason the Reviewer of that commit does not run the checks again. Without a result, with a failed check or uncommitted changes, outside of `worktree` mode, and as soon as the merge brings in a commit, they test as before.

A Board merges one item at a time, however the items were accepted. The others wait in the **Merge Queue**, in the order in which they were accepted. This, too, the human has agreed to. The first of several merges moves the Base Branch, so the others have to merge and test again: in one Sprint that happened to 7 of 28 merges, and test suites that ran side by side slowed each other down. As long as merges do not overlap, each item is tested at most once, on top of everything that was merged before it. These rules belong to it:

- **A merge that waits for a human gives up its place.** That is so when its Finalizer has stopped without a result, is **Waiting for Approval** or has exited. A question that nobody answers during the night must not hold up the rest. If the Finalizer goes on later, two merges can overlap. That does no harm, because `finish` checks for new commits in the Base Branch.
- **A merge that waits for its own tests keeps its place.** An agent can start a test in the background and end its turn until that is through. To Herdr it looks like one that has stopped. Because of that, the next merge began too early twice on 2026-12-31, and one of these items had to be merged and tested again. So the brief has the Finalizer run its tests with `item finalize test`. The process of that command holds a lock, which the system releases however the process ends, also without a board or a Herdr that watches. While somebody has the lock, the Finalizer has not stopped, and it has a minute to go on afterwards. The checks of `item check` count in the same way. A Finalizer that is Waiting for Approval or has exited gives up its place at once, whatever still runs.
- **Nothing keeps the place forever.** What the Finalizer runs without that command does not count, and neither does what a test leaves running, such as a server. A test that has not ended after an hour counts no more: it may hang, and nobody would hear of it during the night.
- **An automatic acceptance is checked again when its turn comes**: whether the checkout is still at the reviewed commit without other changes, and whether the dependencies are Done. An item may wait for a long time, and nobody looks at it in the meantime. What a human accepted is merged as it is then, as it would have been without the queue.
- **An item that changes its status leaves the queue**, and so does one that is reported again or archived. Its acceptance was for what it was before.
- **The queue is in the database, and no process watches over it.** Whoever ends a merge starts the next one, in a Herdr tab of its own. If a sandbox keeps that process from Herdr, the next sync does it.

The price is that work enters the Base Branch before anyone has looked at it. A criterion that is wrong or missing, and a Reviewer that errs, are only noticed afterwards. So is a bad resolution of a merge conflict: the Finalizer makes it after the review. These rules limit the damage:

- **Only reviewed work is accepted.** The checkout has to be at the commit that the Reviewer was given, without uncommitted changes, and the Finalizer may only add merges with the Base Branch. New files count as changes even if the user has Git hide them, and a repository without a commit is not taken for a board without Git.
- **Dependencies come first.** An item that depends on unfinished ones is not accepted. The check at the start does not see a dependency that is added later. `d` does not look for one either, because a human can tell whether it matters.
- **The human comes first.** Whoever accepts, returns or cancels the item, asks for another review or reports it again before the acceptance decides what happens to it. The same holds between a failed merge and the Rework that follows from it. Once a Finalizer has been started the item is accepted: `item review cancel` refuses, and `item finalize cancel` stops the merge.
- **It is not retroactive.** What was approved while `auto_done` was off waits for the human, also after it is turned on.
- **A failure ends it, unless the item has to change.** The item stays in Review, and the human is told once and why. Nothing is tried again. The exception is an item that cannot be merged without a change to its code: the tests fail on it together with the Base Branch, or a conflict has no obvious resolution. The Finalizer declares that, and with `review.auto` on the item goes back to its agent for **Rework**. It comes to Done only through new checks, another review and another merge.
- **It leaves a trace.** The history, `item show` and the TUI say that the item was accepted automatically, on which commit and by which Reviewer's approval.
- **Pushing stays with the human.** The merge is local and can be undone until then.

Both settings are off by default, and a board can turn either off for itself.

## Considered Options

- **Keep the human's acceptance** (ADR 0002): rejected as the only way to work. It remains the default, and each board can keep it.
- **Accept in the process that records the verdict**, as `auto_done` used to: rejected. That process belongs to the Reviewer, whose sandbox may keep it from reaching Herdr, and then no Finalizer starts. The acceptance is a recorded step of the Automatic Review instead. Any process that reaches Herdr can take it, normally the next sync, and only one of them does.
- **Merge without the Finalizer**, as a Reviewer has already judged the item: rejected. The Reviewer sees the item's branch, not what it becomes together with the Base Branch.
- **Test after every merge**, also when it brings in nothing new, as the Finalizer did at first: rejected. In one Sprint that was so for 6 of 18 merges. Each run took more than a minute and slowed down the agents that worked at the same time, and it tested a commit that had already passed.
- **Merge several items at once**, as at first: rejected for the 7 of 28 merges that had to be done again, although the first item of a batch now starts no sooner and the last one waits for all others.
- **Test the queued items together**, as merge trains do: rejected. If the tests fail it takes more runs to find out which item is at fault, and a personal board rarely has more than a few items in the queue.
- **Keep the place of a merge that waits for a human**: rejected. The order would be kept, but one open question would stop every other item of the board.
- **Look for processes in the pane of the Finalizer**: rejected. They would show every command without the help of the agent, but not which of them is a test. A development server, a language server or a tool of the agent itself runs there as well, and the queue would wait for it.
- **Give a Finalizer that has ended its turn more time**: rejected. Tests take from seconds to many minutes, and every real question would hold up the queue for as long.
- **Let one process work off the queue**: rejected, as for Automatic Review. It would have to survive closed tabs, restarts and updates of the plugin.
- **Leave every failed merge to the human**: rejected. Several agents work at the same time, so an item often passes its review and then fails together with what was merged in the meantime. The human could only pass the Finalizer's note on to the agent, which takes no judgement.
- **Return an item after every failed merge**: rejected. No change to the item helps against a missing permission or a Base Branch whose own tests fail, and a round of Rework would hide that from the human.
- **Let the Finalizer change the code**: rejected. That change would enter the Base Branch without a review.
- **Start the next Ready item as well**: still rejected. What to work on next is the Product Owner's decision. [ADR 0004](0004-queued-items-start-by-themselves.md) keeps to that: it starts only items that the human has queued.

## Consequences

- A failed merge and a rejection share `review.max_rework`, so an item cannot go around forever. When no Rework is left it stays in Review, and the human is told once.
- The Reviewer is the last one to look, so its brief says that an approval merges the item.
- `auto_done` without `auto`, for reviews that a human starts, follows the same rules: it no longer accepts work that changed after the review.
- Outside of `worktree` mode items share a checkout, and uncommitted changes of another item stop the acceptance. Boards that want to run unattended should use `worktree` mode.
- An item can wait in the queue for as long as all merges before it take. It is accepted during that time, does not count as **Your Turn** and can be taken out of the queue at any moment.
- A Finalizer that runs a test in the background without `item finalize test` still counts as stopped, as before. So does one that an older version has briefed.
- A question that a Finalizer asks while one of its tests goes on is only noticed when that has ended.
- Items without a branch to merge, in `shared` and `per-item` mode, do not queue: nothing they do moves a Base Branch.
- An item is started from the Herdr session that it belongs to. While that session exists but does not sync, the items behind it wait for two minutes and then go first. If the session has ended, another one starts the Finalizer when it is the item's turn, as for the **Start Queue** ([ADR 0004](0004-queued-items-start-by-themselves.md)). The session may never come back, and nobody would be told that the item still waits.
- The Sprint Review and `D` on a Done item are where a human sees the work for the first time.
