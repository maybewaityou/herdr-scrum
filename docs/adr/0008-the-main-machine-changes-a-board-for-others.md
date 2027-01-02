# The Main Machine changes a board for other machines

On 2027-01-01 the human decided that they can change a **Shared Board** from another **Machine** as well. That one does not write anything itself: it sends a **Change Request**, and the **Main Machine** does what it says, by its own rules, and answers. The human allows this for each machine on the Main Machine, and by default none is allowed. [ADR 0005](0005-machines-share-a-board-through-a-hub.md) had left the other machines with a board that they can only look at. The protocol is the section on changes in `docs/protocol.md` of the project herdr-scrum-hub.

Whoever sits at a laptop sees there that an item is in Review, and had to go to another computer, or log in there, to accept it. The same held for a typing error in a title. Showing the board live made this more annoying, not less.

These rules belong to it:

- **Only the Main Machine writes.** This is the first rule of ADR 0005, and it stays. What another machine sends is a wish, not a row of a table. It says what the human wants, such as to accept S-12, and what they saw when they decided. The Main Machine compares that with the board as it is at the moment at which it acts. If the item was reported again or somebody else has changed the same field, nothing happens, and the answer says how it is now.
- **The same functions, and so the same rules.** A request goes through the functions of `src/service` that the keys and the commands on the Main Machine use. The Definition of Done, **Blockers**, the **Merge Queue** and the refusals are the same, and so is what follows: merges, notifications, and the next item of the **Start Queue**. There is no second set of rules that could be forgotten in a later change. A request has no field that overrules any of them: who has a reason to use `--force` goes to the Main Machine.
- **Allowed for each machine, by a setting on the Main Machine.** `[machines.NAME] may_change = true` in its `config.toml` is the only way. A machine that may change the board decides what happens by itself on the Main Machine: an accepted item is merged, queued items start after the merge, and the text of a description becomes the task of an agent. That is more than most machines need to do their work, and the human trusts some computers more than others. The setting is read anew for each request, so a machine that is not allowed any more cannot do anything from the next one on.
- **Nobody else can switch it on.** No message and no command does it. The **Hub** has no key, so it can neither write a request nor change one. The name of a machine comes from the Hub, which could give the name of an allowed machine to another one. So the request has the name from the **Connection Code** in its signed part, and the two have to agree.
- **It starts no agents, and does not talk to them.** To start an item, write to an agent or begin a review is left out at first. These run programs on a computer with the text that somebody has sent, and use up tokens, so they deserve a decision of their own once the rest has proved itself. There are two consequences of a request that do start one, because they are the rules of the Main Machine and not the wish of the other one: an item that is returned when its agent is gone gets a new one, and what the human has put into the Start Queue goes on after a merge.
- **What belongs to the computer stays there**: pushing ([ADR 0007](0007-a-human-confirms-every-push.md)), boards and machines, the settings, and the start and the end of a Sprint.
- **At once or not at all.** A request has an effect for 30 seconds. If the Main Machine is Offline, it is refused on the machine that asks and never kept for later. The human decides about what they see, and a click that takes effect the next morning would be about something else.
- **Once at most.** The Main Machine takes a request out of its database before it acts. If it is interrupted then, it does not begin again, and the other machine says that it does not know what has happened. Two items instead of one, or a reason that reaches an agent twice, would be worse than to look at the board once more.
- **The answer does not wait for what takes long.** Checks, a merge and the start of an agent can take minutes. A process of its own does them, apart from the **Live Connection**, and the answer only says that they have begun. What becomes of them shows on the board. If nothing does, the history of the item has an event with the reason, because nobody is in front of the screen on which it would have appeared.
- **The history says who has asked.** Each event that a request has led to has the name of the machine. What follows from it is the Main Machine's own doing, and has none.
- **Only the board on the screen asks.** There will be no command for it. An agent on the other machine could use that to accept its own work. The Main Machine cannot tell who has pressed the key, so the other one has to keep to this.

The price is that an allowed machine is as good as the Main Machine for whoever sits at it. All machines sign with the same key. So the setting protects against a machine that was lent, lost or set up for work only, and against a Hub that somebody else controls, but not against both at once.

## Considered Options

- **Let every machine write into its copy and merge the changes**: rejected in ADR 0005, and the reasons still hold.
- **Allow it on every machine that has joined the board**: rejected. A computer that is only there to work on items would be able to accept them.
- **Allow it for each board, or for each action**: rejected for now. A machine joins a board by a command of its own, so the human chooses the boards already. Nobody has asked for a machine that may move an item but not accept it, and each setting is one more thing to understand.
- **Keep what is asked while the Main Machine is Offline**: rejected, as above.
- **Run the commands of herdr-scrum for each request**: rejected. Arguments would have to be put together from what another machine has sent, and the answers would have to be read out of text that is for humans.
- **Open the board over SSH** (`herdr --machine X`): works as before and needs none of this, but takes a login on the Main Machine, which allows everything.
- **Check the requests by the number of a Dispatch**, as the messages about work: rejected. They come from a human who looks at the board, whether or not the item is at work anywhere.

## Consequences

- The **Board Copy** says which machines may change the board, so that the others know whether to offer it. That is for display only. What counts is the setting when the request arrives.
- A Main Machine with only the **Background Timer** looks once a minute, so most requests come too late there. Nothing happens then.
- The name from the Connection Code is kept apart from the one that the Hub reports. A machine that was connected before this takes the name that it has.
- The Main Machine has its half first. Until the board on the other machines can ask, it stays as it was there.
