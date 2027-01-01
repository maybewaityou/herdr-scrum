# A human confirms every push

On 2027-01-01 the human decided that the **Board** can push what is merged, and that it does so only after they have confirmed that one push. `herdr-scrum push` asks the remote where its branch is, shows the commits, the items and where they go, asks once, and pushes. Neither the board nor an agent ever pushes by itself, and there is no setting for that. [ADR 0003](0003-an-approval-can-accept-and-merge.md) and [ADR 0005](0005-machines-share-a-board-through-a-hub.md) leave pushing to the human; this one says how they do it.

With **Automatic Acceptance**, work gets into the **Base Branch** before anyone has looked at it. That is acceptable because the merge is local: it can be looked at, tried and undone. A push ends that. Others fetch the commits, CI and deployments start, and what was secret in them is public. So it is the one point of the whole way at which a human has to stand, however much of the rest runs without them. Until now they had to do it by hand, without seeing which items went along, or to ask an agent, which could not show them either.

These rules belong to it:

- **What was shown is what is pushed.** The plan names a commit, and Git gets exactly that commit as `<commit>:refs/heads/<branch>`, not the name of the branch. What is merged while the human reads is left for the next push, and the command says how much that is. Tags and the commits of submodules do not go along, whatever the settings of Git say.
- **Nothing is ever forced.** There is no option for it. If the remote has commits that the Base Branch lacks, the push is refused before anybody is asked, and Git refuses it if they arrive later. Merging them is a decision about the code, so the command only says how to do it.
- **The settings of Git say where to.** The `pushRemote` or the upstream of the Base Branch counts, as for `git push`. A setting of our own could contradict it, and the human would find out on the wrong remote. Without one, the push is refused with the command that sets it.
- **It never waits for somebody who is not there.** Git and `ssh` do not ask for a password unless the user has said that they may, and each step has a limit. What Git says is shown as it is, except for the user and the password of an address.
- **The board on the screen asks in the same way.** `>` shows the same plan, and **Cancel** is what `Enter` does until the human chooses otherwise. The push then runs in a process of its own, so that it is not cut off when the board closes. That process gets what was confirmed, the commit included, and refuses if the settings lead to another place by now. To try a failed push again begins with the question, because the plan may have changed.
- **The user's own hook decides as always.** `pre-push` runs, its output is shown, and it can refuse.
- **Only on the Main Machine.** The Base Branch of the other **Machines** follows that one, so it may be behind.
- **`--yes` is the confirmation, not a way around it.** It is for a human who has already said that this is to be pushed, in a script or to an agent. An agent that passes it without having been asked does what this decision rules out. The program cannot tell the two apart, so the skill and the help of the command say so, and the history names who it was.

The history of each item that was pushed has an event with who did it, when, to which branch and up to which commit. That is the history that the board has, and it is in every backup without a change to the database. A push without an item of the board leaves no event; Git keeps it in the reflog of `refs/remotes/`.

## Considered Options

- **Push by itself after each merge**, as a setting that is off by default, as ADR 0005 and the roadmap had it in mind: rejected. Together with Automatic Acceptance, nobody would stand between what an agent writes and what others get. A wrong merge costs a `git reset` today, and would cost a revert that everybody sees. The confirmation takes the human a few seconds for a whole day of merges, so there is little to gain. Who wants it all the same can run `push --yes` in a job of their own, and has then decided it where it is visible.
- **Ask for each item when it is accepted**: rejected. Items are often accepted without the human, and several are merged within an hour. One look at all of them says more than a question for each.
- **Push the branch by its name**, as `git push` does: rejected. The board goes on merging while the human reads, so they would confirm one thing and push another.
- **Merge or rebase by itself if the remote is ahead**: rejected. Nobody has tested the result, and a rebase would change the commits that the items are recorded with.
- **Offer `--force-with-lease`**: rejected. On the Base Branch it would only ever repair a history that somebody has rewritten, which has to be rare and done by hand.
- **Refuse to run for an agent**: rejected. The human may well ask one to push, and it could run `git push` instead, which shows and records nothing. The command makes the allowed way the better one.
- **A table for the pushes**: rejected for now. It would also record those without an item, and nothing reads that yet.

## Consequences

- The remote is asked at every run, also with `--dry-run`. Without a connection there is nothing to show.
- The password in an address is hidden, but it is still in the settings of Git, where every agent can read it. A credential helper or `ssh` is the better place.
- On a board without a **Finalizer**, the human merges by hand. The command then recognises an item by the name of its branch in the merge commit, or by its branch once it is Done. It misses one that was squashed or whose branch is gone after a fast-forward; the number of commits is right in any case.
