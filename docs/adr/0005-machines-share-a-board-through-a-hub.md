# Machines share a board through a hub

On 2026-12-28 the human decided that a computer which is always on plans the work and hands it to their other computers, that each of these shows the same **Board** live, and that the data goes through a service of its own, in a project of its own. Each **Shared Board** has one **Main Machine**, whose database stays the only place where that board changes. The **Hub** keeps a copy for the other **Machines** and carries **Dispatches**, reports and commits between them. It knows none of the board's rules, and a board that is not shared works without it, as before.

Several agents and their test suites at once fill one computer. With more computers more of them can run at a time.

These rules belong to it:

- **One machine writes.** Two databases that both change would both create `S-106` and its branch, and no rule could tell afterwards which of two moves the human meant. What happens on another machine reaches the Main Machine as a message, which has to pass the same guards as any other change.
- **The human says which machine, and says it once.** That is part of the decision to start an item. An agent on the Main Machine may split requirements into items and propose a machine for each. Once the human has confirmed this, the **Start Queue** dispatches each item as soon as everything it depends on is Done and its machine has room ([ADR 0004](0004-queued-items-start-by-themselves.md)). Later the queue may also choose a machine that has room, because this says nothing about what is to be done.
- **Each machine has room of its own.** `[wip_limits] in_progress` counts the items on one machine, not all those of the board. It exists because agents and test suites slow each other down, and they only do that on the same computer. A machine can have a number of its own. On a board whose items all run here, nothing changes.
- **Only the work moves.** The worktree, its **Preparation**, the agent and the checks are on the other machine until the **Completion Report**, and the commits come with that report. Review, acceptance, the **Merge Queue** and the merge stay on the Main Machine, so [ADR 0003](0003-an-approval-can-accept-and-merge.md) holds as it is. A **Rework** goes back to the machine that did the work.
- **What passed there has passed.** The checks of the Definition of Done that ran on the other machine count for their commit, and the item says where they ran. To run them again here would undo what the other machine was for. The **Finalizer** still tests here whenever the merge brings in something new.
- **Offline is not gone.** A machine that nobody hears from may be asleep, cut off, or hard at work. Its items keep their state, the board says since when it is **Offline**, and the human can take an item back at any time. Nothing is dispatched to a machine that is Offline: an item in the Start Queue waits until it is back, and lets later ones for other machines pass. A Dispatch that has not been picked up after two minutes is withdrawn. The item then stays Ready and is **Your Turn**, as after any other start that failed. Nothing is tried twice.
- **A late message does nothing.** Every Dispatch has a number, and all messages about it carry that number. Once an item has been taken back or dispatched again, what the earlier machine still sends is noted and has no effect.
- **The Hub cannot give orders.** A Dispatch runs a program on another computer, so whoever controlled the Hub would control them all. That is why machines sign what they send, with a key that the Hub never sees. The arguments that an agent starts with, such as one that skips its questions, always come from the settings of the machine it runs on.
- **Every machine follows the Base Branch, and none is overwritten.** After a merge the new commits go to every machine. The branch itself only moves by a fast-forward, and only while nothing is uncommitted.
- **Pushing stays with the human**, as in ADR 0003. The machines follow by themselves, but GitHub gets nothing without a confirmation. A setting may do without that later. It will be off by default.

The price is one more program to run, update and back up. While it is down, the board on the Main Machine goes on, the other machines show what they had last, and their reports wait. The Hub can read what a Shared Board and its commits contain, so it belongs on a computer of the human. And other machines can only look at the board for now: who wants to change something does so on the Main Machine.

## Considered Options

- **Open the one board over SSH** (`herdr machine add`, `herdr --machine X`): rejected, although it works today and copies nothing. Every computer needs a login on the others, which takes the most effort on Windows, and a browser can never show the board that way. In a trial, a machine that had frozen held up each command for it for more than 40 seconds.
- **Keep a database on every machine and merge the changes**, with CRDTs or a replicated SQLite: rejected. That merges rows, not decisions. Two machines could start the same item, or merge at the same time.
- **Make the service the board, with herdr-scrum as its client**: rejected. The guards and both queues work next to a repository and its agents. They would have to be written a second time, in another language, and no board would work without the network.
- **Have an agent stay at work and hand out the items**: rejected. An agent splits the requirements, proposes the machines and queues what the human confirms. What follows needs no judgement, only something that notices when an item is Done or a machine has room. An agent that waited for this would use up tokens, lose the thread in a long Sprint, and hand out nothing more once its session has ended. The Start Queue is in the database and has none of these problems.
- **Hand over commits through GitHub**: rejected. Unreviewed work would be pushed before the human has decided on it, and every machine would need access to the repository there.
- **Send the changes of single items instead of a copy of the database**: rejected for the board in the terminal. It reads nearly every table, so each of its views would need a second source. The copy is complete, and small enough: a database of 4.2 MB takes 0.9 MB compressed. For a web page, which must not depend on the tables, the Main Machine will publish the items as documents, with the states already worked out.
- **Take a machine that nobody hears from for ended**, as for a Herdr session: rejected. A session that cannot be reached on the same computer has ended. A computer that cannot be reached has usually only lost its connection.

## Consequences

- On the other machine an item has the same key, in a board of its own that only holds what was dispatched there. Starting, sync, blocks, checks and reports work on it as they are. Such a board creates no items, so a repository whose board there already has some cannot take part.
- Each machine needs what agents need here: a clone of the repository, the tools, an agent that is logged in, and the files that Git ignores. The Main Machine sends none of these.
- The copy has the schema of the Main Machine. An older herdr-scrum cannot open it, and says that it has to be updated.
- A message should arrive within seconds, but the **Background Timer** runs once a minute. So a process stays connected, which M14 avoided because an update does not restart it. This one ends by itself once its build has been replaced, and launchd or systemd starts the new one. The Background Timer does the same step, so nothing depends on that process.
- The protocol is `docs/protocol.md` in the project herdr-scrum-hub. A change starts there. It has a version, because the machines are not all updated at the same moment.
- Backups do not contain the token and the key of a machine. They belong to the computer.
- All machines belong to one human. Several people on one board are still not planned.
