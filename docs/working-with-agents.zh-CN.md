# 与 Agent 协作

[← README](../README.zh-CN.md) · [English](working-with-agents.md) | **简体中文**

## 启动工作项

`item start` 要求工作项处于 **Ready** 状态,且看板关联了仓库。它为工作项打开一个标签页,在其中启动 Agent,并发送生成的[任务简报](#任务简报)。在哪个工作区、哪份检出里启动,由[工作区模式](#工作区模式)决定。分配给另一台机器的工作项,或者加了 `--on NAME` 时,[在那台机器上启动](machines.zh-CN.md#在另一台机器上启动工作项)。

使用 `--dry-run` 可以只查看提示词和标签而不改动任何东西。将工作项移回 Ready(或 Backlog/Cancelled)会清除其关联;在共享模式下,受管理的标签页也会关闭。若关联的 Agent 已不存在,该失效关联会被自动清除,而不会阻塞下一次启动。

TUI 在工作线程中执行真正的启动:按下 Start 后启动对话框立即关闭,准备 worktree 和启动 Agent 期间看板保持响应,顶部状态栏显示 `启动中 S-1` 直到关联落地。卡片和详情会显示当前步骤和已用时间,例如 `正在运行 setup… 42 秒`;CLI 则把每一步输出到 stderr。对已在启动中的工作项再次按 Start 会被忽略,SQLite 的关联步骤也会拒绝第二次启动,作为最后一道防线。准备期间编辑了工作项,Agent 会收到新内容;把它移出 Ready,就不会启动 Agent。

### 已有的进度

工作项再次启动时(例如你把它放回了 Ready,或者从另一台机器[收回](machines.zh-CN.md#收回工作项)了它),如果之前已经做过一部分,就不会从头开始:

- **提交**:在它的分支上(例如 `scrum/demo/s-12`),而[基础分支](#基础分支)还没有的;
- **没有提交的改动**:在它的 worktree 里的。从另一台机器送回来的保存在 `refs/scrum/saved/s-12`,启动时放进 worktree,仍然是没有提交的样子。之前哪些已经暂存,不保留。

新的 Agent 接着做。任务简报写明之前是在哪台机器上做的、在哪里能找到,并要求先看 `git log` 和 `git diff`。工作项被[退回返工](review-and-merge.zh-CN.md#返工rework)过时,退回的原因也在简报里。命令和看板会说明 Agent 接着什么做:

```text
earlier:   S-12 goes on with the commits and the uncommitted changes on scrum/demo/s-12
```

- 这样的工作项总是在 [worktree](#worktree) 里启动,即使看板用的是别的工作区模式:只有在那里 Agent 才找得到这个分支。主检出已经检出工作项的分支时,Agent 改在主检出里工作:保存的改动放进主检出,任务简报写明那里有什么。
- worktree 里的内容不会被覆盖。里面有别的改动,和保存的不一样时,Agent 接着 worktree 里的做,启动时的提示和任务简报写明另一份在哪个引用里。Agent 从那里拿过来还需要的,并在[完工报告](review-and-merge.zh-CN.md#完工报告completion-report)里写明没有拿过来的。
- 分支还在这些改动所基于的提交上时,保存的改动才算数。

在[另一台机器](machines.zh-CN.md#在另一台机器上接着做)上启动时,Agent 同样能得到这些内容。

### 同时启动多个工作项

要同时启动多个工作项,先用 `Space` 标记再按 `s`,或给 `item start` 传入多个 key。这些 Agent 并行启动,类型相同;请使用 `worktree` 模式,避免它们同时修改同一份检出。每一项都必须处于 Ready;用 `item start` 时,依赖还必须已经完成。否则一个都不会启动,错误信息会列出所有不满足条件的项。需要等待的工作项可以[之后自动启动](#排队启动);在看板上按 `s` 时总是可以这样做。开始启动后各项互不影响:失败的项留在 Ready,其余照常运行;TUI 会在状态栏列出失败项,CLI 则以非零状态退出。

同一个仓库一次只创建一个 worktree,否则 Git 可能失败。所以这些启动会短暂地互相等待,由不同的命令启动时也一样。[准备步骤](#准备-worktree)仍然并行。

### 排队启动

你选好要做哪些工作项,看板在条件满足时启动它们:

```bash
herdr-scrum item start S-1 S-2 S-3 --queue
```

现在就能启动的马上启动,其余的进入启动队列。在看板上,标记几项后按 `s`:对话框写明哪些马上启动、其余各在等什么,确认后就会排队。你没有选的工作项从不自动启动([ADR 0004](adr/0004-queued-items-start-by-themselves.md))。

- 工作项[依赖](commands.zh-CN.md#依赖)的各项全部 Done,而且这台电脑上[在途的工作项](sprints.zh-CN.md#容量与-wip-上限)少于 `[wip_limits] in_progress` 时启动:In Progress 的,加上启动队列正在启动 Agent 的。其他机器上的工作项不占这里的名额,它们等的是[那里的空位](machines.zh-CN.md#给其他机器的工作项排队)。有几台机器时,也可以[由队列选](machines.zh-CN.md#由队列选机器)在哪台上启动。没有设置这个上限时只等依赖。要超出上限启动,运行不加 `--queue` 的 `item start`;超出那台机器的上限时它会提醒一句。
- 所依赖的各项还必须已经合并,这样工作项的 worktree 里才有它们的改动。[收尾 Agent](review-and-merge.zh-CN.md#接受与合并) 会先合并,再把工作项移到 Done。没有配置它时,你一接受就是 Done,分支由你自己合并;在那之前,后面的工作项留在队列里:「排队等待启动 · 等 scrum/demo/s-1(S-1)合并进 main」。合并以后(包括 fast-forward),下一次同步就会启动它。以你本地仓库里、等待的那一项的[基础分支](#基础分支)为准,所以在 GitHub 上合并以后要先拉取。没有自己分支的工作项不会让别的项等待:它不是在 `worktree` 模式下做的,或者你已经删除了它的分支。
- 用 squash 或 cherry-pick 合并时,Git 看不出分支已经合并。这时用 `herdr-scrum item start S-2` 启动等待的那一项,或者删除 S-1 的分支,等它的各项就都会继续。详情、`item show` 和排队的命令也会这样提示。不加 `--queue` 的 `item start` 从不等待合并,只在还没合并时提醒一次。
- 先排队的先启动:在命令行按 key 的顺序,在看板上从上到下。还在等依赖的工作项不挡住后面的。[转交](machines.zh-CN.md#带走一台机器)过来、还在等最后一份进度的工作项,等待期间保留自己的位置。
- 详情和 `item show` 显示「排队等待启动 · 等 S-1」、「排队等待启动 · 等空位,前面 2 项」或「排队等待启动 · “进行中”有空位时是下一项」(命令行里是 `queued to start · waits for S-1` 等)。卡片上地方小,显示「排队启动 · 等 S-1」、「等 S-1 合并」、「排队启动 · 前面 2 项」或「排队启动 · 下一项」。`item show --json` 里是 `queued_start`。工作项留在 Ready,不算[轮到你](board.zh-CN.md#轮到你)。
- 标记的工作项里有已经在队列里的,不影响其他项:对话框列出它们各在等什么,确认后它们的位置和 Agent 都不变。`item start --queue` 则会全部拒绝,并列出这些项。
- 要取消排队,在工作项上按 `s`,再按 `c` 和 `y`,或者运行 `item unqueue S-2`;正在启动它的 Agent 时也可以。有标记时 `s` 针对的是标记的项,所以先按 `Esc` 或 `q` 清除标记。工作项离开 Ready 或被归档时,自动离开队列。不加 `--queue` 的 `item start` 会不等待,直接启动它。
- 启动失败时不会重试,例如 `setup` 失败,或者 Agent [启动时要你确认](#agent-启动时要你确认)。工作项留在 Ready、离开队列、算轮到你,并[通知你一次](facilitator-and-notifications.zh-CN.md#通知),写明原因。它等待的工作项被取消或归档时也一样。其他工作项不受影响。你启动它、让它重新排队或把它移走之后,不再算轮到你。
- Agent 是排队时选的那一种。任务简报和其他设置以启动时为准,所以排队期间仍然可以编辑工作项。
- 不需要打开看板;关掉 Herdr 或重启电脑也不会改变队列。空出位置的命令会接着启动下一项,在工作项旁边的 Herdr 标签页里进行,做完自动关闭。没有命令会注意到的情况,例如 Agent 的窗格被关掉,由下一次同步处理,例如[后台定时任务](facilitator-and-notifications.zh-CN.md#后台定时任务)的同步。有几个 Herdr 会话时,见[工作项在哪个会话里启动](#多个-herdr-会话)。
- `item start --queue --dry-run` 显示现在会启动的工作项的提示词,以及其余各在等什么。

### 让 Agent 拆分工作

工作项不必自己写。在仓库里对一个装了[技能](#agent-技能)的 Agent 说出你要什么;有[多台机器](machines.zh-CN.md)时,在看板的主机上说。它把需求拆成工作项,用一张表给你看:每一项是什么、做到什么算完成、依赖哪几项、由哪台机器做、什么时候启动。你确认之前,看板上什么都不会有。

确认以后,Agent 建好这些工作项并全部排队,之后就可以关掉它。每一项都由看板按[上面](#排队启动)的规则启动。

- 由哪台机器做由你决定,Agent 只提出建议;你[写明了哪些机器优先](machines.zh-CN.md#由队列选机器)时,它就留给队列去选。
- 接受工作项(除非看板开启了[自动接受](review-and-merge.zh-CN.md#自动接受automatic-acceptance))、增加新的工作项和[推送](review-and-merge.zh-CN.md#推送已合并的工作),也仍然由你决定。
- [技能](../skills/herdr-scrum/SKILL.md#split-requirements-and-queue-all-the-work)里写明了 Agent 怎样做,并有一个用两台机器的例子。

### 来自另一台机器的工作项

这台电脑加入了另一台机器的看板时,那台机器可以让 Agent 在这里工作。工作项一到,它们就自己启动,不受上限限制,而且总有自己的 worktree。这台电脑要准备什么、以哪边的设置为准,见[让 Agent 在另一台机器上工作](machines.zh-CN.md#让-agent-在另一台机器上工作)。

这样的工作项被[退回返工](machines.zh-CN.md#退回返工)时,这里的 Agent 会收到原因,或者在同一个 worktree 里启动新的 Agent。它[完成以后](machines.zh-CN.md#工作项完成以后),这里的 Agent、worktree 和分支会自动清理。

## 工作区模式

```toml
workspace_mode = "shared"   # shared | per-item | worktree
```

### `shared`

这是默认模式。启动时把看板绑定到一个名为 `<board name> · scrum` 的 Herdr 工作区,在其中为工作项打开一个标签页(标签为 `[S-12] title`),并把工作项关联到工作区/标签页/窗格/Agent。在 `herdr agent list` 里,这个 Agent 叫 `scrum-<board-slug>-s-12`,审核和收尾的 Agent 以 `review-`、`finalize-` 开头(Herdr 的名字最多 32 个字符,放不下时会缩短看板名)。之后的启动会复用同一工作区并再开一个标签页,于是项目的所有 Agent 都在一起。工作区创建后,其根标签页会被重命名并用于第一个工作项,避免留下空标签页。如果共享工作区已被关闭,下次启动会重新创建它;并发的首次启动会通过 SQLite 原子化解决(竞争失败的一方会关闭自己重复创建的工作区)。

### `per-item`

设置 `workspace_mode = "per-item"` 可保留旧行为:每次启动都创建独立工作区,并且不单独跟踪标签页。

### `worktree`

设置 `workspace_mode = "worktree"` 可让每个工作项拥有独立的 Git 检出。首次启动会创建(或检出)名为 `scrum/<board-slug>/<item-key>` 的分支,把该 worktree 作为[它自己的 Herdr 工作区](#每个工作项一个工作区)打开,并在其中运行 Agent;任务简报里的 `{repo_root}` 会指向 worktree 路径。重复启动同一工作项时按分支复用已有 worktree,不会堆积新检出,新的 Agent [接着里面的内容做](#已有的进度);启动失败时只回滚 Herdr 标签页/工作区,检出和未提交的改动都会保留。该模式**不会自动删除** worktree 和分支:配置 `[finalize] agent` 后,Review → Done 门禁会在合并后自动移除两者;否则合并后请用 `herdr worktree remove --workspace <id>`(或 `git worktree remove <path>`)和 `git branch -d <分支>` 清理。

如果只删掉了 worktree 的目录,Git 仍登记着它:重新启动工作项、用新 Agent 返工、开审核 Agent(看板没有校验命令时 Automatic Review 开审核 Agent 也一样),以及运行校验(包括接受和 Automatic Review)时,会在原来的位置按工作项的分支重新开出 worktree,并提醒其中没有提交的改动已经没有了。只清除这一个 worktree 的登记,不动别的;被锁住的(`git worktree lock`,例如所在磁盘没有插上)不会清除,命令会拒绝并说明原因。worktree 已经被移除时,启动或重新启动工作项、用新 Agent 返工和开审核 Agent 会在看板记录的位置重新开出它,即使 Herdr 后来被设置为在别的目录创建 worktree。目录还在、里面却检出了别的分支或处于 detached HEAD 时,什么都不改动:命令会拒绝,并给出在那个目录里切回工作项分支的 `git -C ... switch ...` 命令;请自己运行,因为那里可能有人正在工作。

把 `workspace_mode` 从 `worktree` 改成 `shared` 或 `per-item` 以后,只要工作项的分支上还有基础分支没有的提交,审核者、返工的新 Agent 和完成定义的校验(`item check`、接受和 Automatic Review)都仍按 worktree 处理工作项:worktree 已经移除时,会先在看板记录的位置重新开出它,即使 Herdr 后来被设置为在别的目录创建 worktree。看板显示的改动、进度和徽章也按同一个分支判断,与校验一致。分支上没有提交或提交都已合并时,按新的模式走。释放工作项时——解除关联、归档,以及关闭冲刺或时间盒结束时工作项返回 Backlog——也按同一个模式判断:分支还有未合并提交时,受管理的标签页保持打开,工作区徽章按 worktree 清除,worktree、提交和检出都保持原样。

<a id="checkout-of-your-own"></a>Agent 不会在你自己的检出里工作。工作项的分支检出在别的目录里,而不是在[看板为它建的 worktree](review-and-merge.zh-CN.md#own-worktree) 里时,启动或重新启动工作项、用新 Agent 返工、开审核 Agent 和运行校验都会被拒绝,那个目录里什么都不会改变。拒绝给出的命令把分支换回工作项的 worktree:你的目录保留全部文件,停在同一个提交上(detached HEAD)。运行之后再试一次即可。看板没有启动过的工作项不同,因为那是你自己在做:校验和审核 Agent 就看你的目录,只有启动和用新 Agent 返工会被拒绝。

在 worktree 内,`herdr-scrum` 和看板快捷键使用主检出的看板。只有主检出没有看板,或该 worktree 在旧版本里已经有了自己的看板时,才使用以 worktree 命名的看板;用 `herdr-scrum boards archive <slug>` 归档后者,就会改用仓库的看板。若看板的 `repo_root` 不在 Git 工作树内(例如一个包含多个仓库的工作区目录),启动会回退到默认的 `shared` 模式并给出警告,而不是直接失败。

### 每个工作项一个工作区

有 worktree 的工作项,从启动到合并,在一台电脑上只有一个 Herdr 工作区。在那里处理它的都是其中的标签页:它的 Agent、返工的 Agent、校验、审核 Agent 和收尾 Agent。你关掉这个工作区以后,下一步会重新打开它。一步结束而里面没有别的标签页时,会留下一个名为 `shell` 的标签页,让工作区开着等下一步。

它与仓库的工作区归入同一组。工作项还没有 worktree 时,例如正在从[另一台机器](machines.zh-CN.md#其他机器做完的工作项)取回提交,标签页也开在仓库的工作区里。仓库的工作区这样确定:

- 你在仓库里已经打开的工作区。有几个时,用你运行命令或打开看板的那一个,否则用最早打开的。
- 一个也没有时,看板打开一个名为 `<board name> · scrum` 的工作区。如果仓库只开在某个工作区后来新建的标签页里,而这个工作区最初是在别处打开的,也算没有,因为 Herdr 只看第一个标签页。

看板为仓库打开的工作区,在不再有打开的 worktree 以后,由下一次同步关闭。你在用它就会保留:你给它改过名、在里面新开过标签页或窗格、运行过命令,或者正看着它。

收尾 Agent 合并工作项以后,工作项的工作区连同里面的一切一起关闭。`worktree` 模式下,取消工作项时它也会关闭,但 worktree 保留。如果你在里面开了自己的标签页,或者就在里面取消,工作区也会保留。Agent 留在后台的程序[也会结束](#agent-留在后台的程序)。

旧版本可能把看板的共享工作区开在了某个工作项的 worktree 里。它不再被使用,`shared` 模式下也一样,即使这个 worktree 已经不在了:看板会在仓库里另开一个。旧的那个里面没有东西在运行时,就可以关掉。只要它还开着、worktree 也还在,这一个工作项就不能有自己的工作区,它的新标签页开在仓库的工作区里。

### 提交

worktree 模式下审核 diff 与 finalize 合并都以 commit 为准,因此内置任务简报会要求 Agent 在完成前把改动提交到该工作项的分支;移动进入 Review 时,如果检出仍有未提交改动会打印警告(但不阻止移动),审核提示词也会要求审核者额外检查 `git status` / `git diff HEAD`。`shared` 与 `per-item` 模式下审核者直接查看工作树、finalize 也没有分支可合并,所以简报不要求提交;若你仍要提交,请只暂存属于该工作项的文件,因为检出中可能还有别的工作项的在途改动。

## 基础分支

新的工作项分支从该工作项的**基础分支(Base Branch)**切出,与主检出停在哪个分支无关。基础分支依次取 `[boards.<slug>.worktree] base_branch`、全局的 `[worktree] base_branch`、主检出的当前分支。启动时会把它记录在工作项上,审核 diff 和 finalize 合并都使用记录的分支,所以之后修改配置只影响后来启动的工作项。只要工作项分支还在,重新启动就沿用原来的基础分支。`item edit KEY --base-branch BRANCH` 可以修改记录的基础分支,`item edit KEY --clear-base-branch` 清除记录,让设置重新生效;工作项的分支和上面的进度保持不变。`item show` 和 TUI 详情会显示它。Git 无法解析该分支,或者没有配置而主检出处于 detached HEAD 时,启动会被拒绝;Git 可以把它解析为本地分支、`origin/main` 这样的远端分支或标签。工作项自己的分支不能当它的基础分支:没有记录也没有配置,而主检出正在工作项的分支上时,启动和接受都会被拒绝,直到你把主检出切到别的分支,或者设置 `base_branch`。`shared` 与 `per-item` 模式没有需要合并的分支,因此也没有基础分支。

判断工作项分支是否已合并时,Git 按基础分支的记录或配置名解析,本地分支、`origin/main` 这样的远端分支和标签都可以;如果 Git 无法解析,就按未合并处理,不删除任何东西。开始队列也用同样的规则判断依赖的工作是否已经合并。合并只能进入本地分支:基础分支是远端分支或标签、而工作项的工作还没有合并进去时,接受会被拒绝,并提示把 `base_branch` 设为本地分支;远端分支和标签不会被改动。

基础分支是远端分支或标签时,预备合并队列中的下一项,以及 `item take-back` 后恢复进度时,也同样按 Git 的规则解析它。派发到另一台机器需要真正的本地分支,因为那台机器会把基础分支当作自己的分支来跟随:像 `main~1` 或 `main^{commit}` 这样的写法虽然 Git 能解析,却不是本地分支;基础分支是远端分支或标签时,会在发送任何东西之前拒绝,并提示把 `[worktree] base_branch` 设为要跟随的本地分支。配置的基础分支不是本地分支或不存在时,主机上的 `hub status` 也会给出同样的提示。如果工作项以前从远端分支或标签启动、分支还在,它会沿用记录的基础分支,只改设置没有用:拒绝会说明这一点,并给出把本地分支记录到工作项上、保留已有进度的命令 `herdr-scrum --board <slug> item edit <key> --base-branch <branch>`。开始队列里的工作项也同样被放弃:它只离开队列一次,人会收到原因,不会再反复尝试。

显示这块看板的其他电脑,会自动[得到这个分支的新提交](machines.zh-CN.md#每台机器上的基础分支)。

## 准备 worktree

新 worktree 里只有 Git 跟踪的文件,没有 `.env`、`node_modules` 这类内容。启动 Agent 之前会先做两步准备:

1. 主检出的根目录有 `.worktreeinclude` 时,从主检出复制**既**匹配它、**又**被 Git 忽略的文件。语法与 `.gitignore` 相同:

   ```gitignore
   .env*
   !.env.example
   node_modules/
   ```

   worktree 里已有的内容保持不变。符号链接仍复制为链接,检出内部的其他 Git 仓库会跳过。工作项分支没有忽略的文件不会复制,以免 Agent 把它提交进去;启动时会用警告列出这些文件。
2. 在 worktree 里用 `sh` 运行 `[worktree] setup` 命令(例如 `pnpm install`)。[你的 shell 能找到的程序](#setup-和校验用哪个-path),它也能找到。

任意一步失败,或者超过 `setup_timeout_secs`(默认 600 秒),就不会启动 Agent,工作项留在 Ready。错误信息以命令最后的输出结尾,并作为 `preparation_failed` 事件保存在工作项历史里。每次启动都会重新执行这两步,所以排除原因后直接再启动即可;也因此,这个命令要能在已经准备过的 worktree 里重复运行。因超时、Ctrl-C 或退出 TUI 而中断时,setup 和它启动的所有进程会一起停止。审核和收尾的 Agent 直接使用 worktree 的现状,不再准备。

```toml
[worktree]
# base_branch = "main"    # 新 worktree 从这里切出并合并回来;默认:主检出的当前分支
# setup = "pnpm install"  # 每次启动 Agent 前在 worktree 里运行
# setup_timeout_secs = 600 # 也限制复制 .worktreeinclude 所列文件的时间
```

### setup 和校验用哪个 `PATH`

setup 和[完成定义](review-and-merge.zh-CN.md#完成定义definition-of-done)的校验,在终端里和自动审核的标签页里,用的就是那里的 `PATH`,包括 `nvm use` 或虚拟环境做的改动。在 Herdr 里打开的看板由 Herdr 服务端启动,服务端的 `PATH` 里往往没有 nvm、bun 或 Homebrew。所以在这样的看板和插件的钩子里,它们用你的 shell 的 `PATH`:

- 第一次要运行 setup 或校验时,herdr-scrum 以登录且交互的方式启动一次 `$SHELL`,只取它的 `PATH`,不带入其他环境变量。zsh、bash 和 fish 都可以。改了 shell 的启动文件后,按 `q` 或 `Ctrl-C` 退出看板再重新打开。
- 这个 shell 没有终端:启动文件输出的内容不会显示,里面的提问也得不到回答。取到 `PATH` 后,或者满 10 秒时,它和它启动的所有进程都会被停止。
- 取不到,或者没有设置 `$SHELL` 时,用 Herdr 服务端的 `PATH`。如果命令这时失败,输出的最后一行会说明这一点。

## Agent 类型与参数

没有另外指定时,`item start` 和看板的启动表单使用 `default_agent_kind` 设置的 Agent;没有设置时是 `claude`。在 TUI 中,Agent 字段是 herdr 所支持类型的下拉框:Enter/Space 打开,↑/↓ 或 j/k 选择,Enter 确认。若 `default_agent_kind` 不在内置列表中,它仍会排在最前面,以便自定义值依然可选。

Herdr 支持按类型设置原生 Agent 参数。在[配置](configuration.zh-CN.md)中按类型设置,即可让它们对每次启动生效,包括 TUI 的 `s` 流程:

```toml
default_agent_kind = "claude"

[agent_args]
claude = ["--dangerously-skip-permissions"]
```

CLI 上的 `--agent-arg` 会代替本次启动的全部已配置参数,包括下面那张表里的。注意,像 `cc () { claude "$@" --dangerously-skip-permissions; }` 这样的 shell 函数并不是可执行文件,herdr 无法按名称启动它;`agent_args` 的等价配置才能让 `cc` 这类启动方式生效。

<a id="extra-agent-args"></a>还可以按 Agent 的用途再加参数,例如让简单的工作项用较低的推理强度。`[extra_agent_args.<类型>]` 是某一种 Agent 的这些参数,接在 `[agent_args]` 的参数后面:

```toml
[agent_args]
claude = ["--dangerously-skip-permissions"]

[extra_agent_args.claude]
easy = ["--effort", "medium"]
medium = ["--effort", "high"]
hard = ["--effort", "xhigh"]
review = ["--effort", "high"]
finalize = ["--effort", "medium"]
```

| 键名 | 哪个 Agent 得到这些参数 |
|---|---|
| `easy`、`medium`、`hard` | 做这种[难度](commands.zh-CN.md#难度)的工作项的 Agent,包括[返工](review-and-merge.zh-CN.md#返工rework)时新启动的。没有难度的工作项按中等算。 |
| `review` | [审核者](review-and-merge.zh-CN.md#agent-审核),不看工作项的难度。[兜底审核者](review-and-merge.zh-CN.md#fallback)用它自己那一种的参数。 |
| `finalize` | [收尾 Agent](review-and-merge.zh-CN.md#接受与合并),不看工作项的难度 |

- 每个键都可以不写。不写就什么都不加,也不会替你设置推理强度。键名写错时会报错,并列出可以用的键名。
- 和 `[agent_args]` 不同,`[extra_agent_args]` 下不能直接按类型写参数:在 `[extra_agent_args]` 下写 `claude = [...]` 会报错,并说明要写成 `[extra_agent_args.claude]` 小节,里面可以写 `easy`、`medium`、`hard`、`review` 或 `finalize`。
- 这些是 Agent 自己的参数,所以每种的写法不同:`claude` 是 `--effort`,`pi` 和 `omp` 是 `--thinking`,`codex` 是 `-c model_reasoning_effort=...`。让难的工作项换一个模型也是这样写。
- 同一个参数不要在两张表里都写。否则 Agent 会收到两次,怎样处理由它自己决定。
- 环境变量 `CLAUDE_CODE_EFFORT_LEVEL` 优先于 `--effort`。设置了它(写在 Claude Code 的设置里也算),这里的推理强度就不起作用。
- 工作项按 Agent 启动时的难度取参数,所以在[队列](#排队启动)里时还可以改难度。已经在运行的 Agent 保持启动时的参数,工作项被退回时也一样。
- `item start S-1 --dry-run` 会输出这些参数。`item review start` 和 `item finalize start` 要加 `--dry-run --json`,参数在 `agent_args` 里。

## 任务简报

任务简报由模板生成。在 `[start]` 中设置内联文本或文件路径(二选一);未知占位符会原样保留,`doctor` 会列出它们:

```toml
[start]
# prompt_template = "Working on {key}: {title}\n\n{description}"
# prompt_template_file = "/absolute/path/to/brief.md"
```

可用占位符:`{key}`、`{title}`、`{kind}`、`{priority}`、`{points}`、`{repo_root}`、`{description}`、`{acceptance}`、`{earlier_work}`(之前已经做过的部分,没有则为空,见「[已有的进度](#已有的进度)」)、`{rework_reasons}`(历次从 Review 退回的原因,没有退回过则为空,见「[返工](review-and-merge.zh-CN.md#返工rework)」)、`{definition_of_done}`(见「[完成定义](review-and-merge.zh-CN.md#完成定义definition-of-done)」)、`{commit_instructions}`(`worktree` 模式下展开为报告前的步骤,`shared`/`per-item` 模式下为空)、`{steps_instructions}`(怎样报告工作的步骤,见「[Agent 做到了第几步](#agent-做到了第几步)」),以及 `{report_instructions}`(报告完工或受阻的命令,见「[完工报告](review-and-merge.zh-CN.md#完工报告completion-report)」;还有怎样[等一条命令](#item-test))。`worktree` 模式下的自定义简报若省略 `{commit_instructions}`,仍会自动追加这些步骤,避免 finalize 合并漏掉未提交的改动;任何简报省略 `{earlier_work}`、`{rework_reasons}`、`{steps_instructions}` 或 `{report_instructions}` 时都会自动追加。未设置的字段渲染为 `(none)`。两者都未配置时使用内置模板。

报告前的步骤是提交工作。完成定义里有带 `check` 的条目时,还会让每个工作项只完整跑一遍校验:Agent 改的过程中只运行和改动有关的测试;然后提交;配置了[收尾 Agent](review-and-merge.zh-CN.md#接受与合并) 时合入一次[基础分支](#基础分支);再运行一次 [`item check`](review-and-merge.zh-CN.md#item-check),通过后马上报告。没有这样的条目时,以及在 `shared` 和 `per-item` 模式下,内置模板只要求运行相关测试。返工消息里说的也一样。

<a id="merge-once"></a>校验通过时,基础分支常常又有了新提交。Agent 不会因此再合并、再校验:那样全部校验要重跑一遍,而收尾 Agent 本来就会合入最新的基础分支并测试。代价是,和这些新提交的冲突要到合并时才会出现。解决方式显然时由收尾 Agent 解决,否则工作项[退回给它的 Agent](review-and-merge.zh-CN.md#unmerged)。

- 校验没通过时,Agent 修好、提交后直接再校验,不用再合并。只有两种情况再合并一次:失败的原因在基础分支上已经修好,或者工作项写明要等另一项的内容。
- [合并失败](review-and-merge.zh-CN.md#unmerged)以后,Agent 先合入基础分支,再解决问题。这一次代替了校验之前的那次合并。

各种任务简报里,`herdr-scrum` 能找到当前运行的版本时只写命令名,否则写完整路径。

任务简报的命令在需要时会为分支名和引用名加 shell 引号:普通的名字保持原样,含引号、`$` 或 `;` 的名字仍然作为一个词传给 Git。

### 语言

```toml
agent_language = "zh"       # 简报与 Agent 回复语言:en | zh | 任意语言名
```

`agent_language` 控制所有面向 Agent 的任务简报(`item start`、`item review start` 与 finalize 门禁)的语言,并指示 Agent 用该语言进行过程说明、填写 `--note`、给出最终总结。`en`(默认)与 `zh` 使用内置本地化简报;其它任意非空值(例如 `"Japanese"`)保持英文简报并追加明确的输出语言指令。命令、代码、标识符与命令输出保持原样。它与 `[ui] locale` 相互独立——后者只本地化 TUI 界面。自定义 `[start] prompt_template` 仍以你的模板为准,但同样会追加该语言指令。

## Agent 启动时要你确认

Agent 接手工作之前,可能先有自己的问题要问。例如 Codex 第一次在某个仓库里运行时,会问你是否信任这个目录。这只能由你回答:此时不会发送任务简报,看板会停下并说明,例如:

> S-1 needs you: the Reviewer codex is Waiting for Approval in ~/work/demo; answer it (`f` on the board), then start the review again (`v`)

看板上显示这类消息时,会按 `[keys]` 的设置写出 `focus` 和对应动作的按键,没有绑定时把动作写明为`未绑定`;详情、历史备注和状态行也一样。命令行里没有按键,所以那里写的是命令,例如 `item focus S-1` 和 `item review start S-1`。

1. 在工作项上按 `f`(或绑定给 `focus` 的键),或运行 `herdr-scrum item focus S-1`,跳到这个 Agent(它的标签页一直开着),在那里回答。
2. 按提示里的键(或命令)重新启动。原来的标签页随即关闭,新启动的 Agent 会收到任务简报:

| 谁在问 | 工作项停在 | 重新启动 |
|---|---|---|
| 审核者,包括[自动审核](review-and-merge.zh-CN.md#自动审核automatic-review)请的 | Review | `v`,或 `item review start S-1` |
| 你启动的工作项的实现 Agent | Ready | `s`,或 `item start S-1` |
| [返工](review-and-merge.zh-CN.md#返工rework)时新启动的实现 Agent | Review | `w`,或 `item rework S-1 "原因"` |
| 收尾 Agent(Finalizer) | Review | `d`,或 `item move S-1 done` |

Codex 的回答对整个仓库有效,包括所有工作项的 worktree,所以每个仓库只会遇到一次。工作项历史里保留这条说明。只有像自动审核那样,不是你当场要求启动 Agent 时,才会[通知](facilitator-and-notifications.zh-CN.md#通知)你;否则命令或看板会直接显示。

为了发现这类问题,每次启动都会在发送简报前多观察新 Agent 五秒。因为其他原因没能启动时,提示会说明原因,标签页也会关闭。

## 给 Agent 发消息

`item prompt` 会向已关联到工作项的 Agent 发送后续消息,并记录一条 `prompted` 事件。`--from-file -` 从标准输入读取。工作项没有关联 Agent,或它的 Agent 在[另一个 Herdr 会话](#多个-herdr-会话)里时会失败;遇到 `agent_blocked` 或 `agent_prompt_stalled` 时**不会**自动重试,请先检查窗格再重发。TUI 的 `p` 键打开消息输入框,并在后台发送。没有送达时看板会说明原因,再按 `p` 可以取回写好的内容;直到这个工作项有消息送达,或者你退出看板。

它只发给能确认是工作项所关联的那个 Agent:它在 Herdr 仍归给这个工作项的窗格里,或者它的 Agent 会话就是关联时记下的那个。只凭名字不算,因为名字是人起的,后来别的 Agent 也可能用同一个。Agent 改了名字、换到别的标签页,或者 Herdr 重启后恢复了它的会话,仍然是同一个。确认不了关联的 Agent 时,什么也不会发出,命令和看板都会说明原因。

Agent 在[另一台机器上](machines.zh-CN.md#给那里的-agent-发消息)工作时,消息会发到那里,命令会说明是哪台机器,但不等 Agent 收到。

`item prompt --capture`(可写作 `--capture 80`)还会在发送后读取 Agent 的最近输出(默认 40 行),记录为 `agent_output` 事件,上限 2 KB。`sync --capture` 会对每个状态发生变化的工作项做同样的事。捕获失败只会告警,不会让 prompt 或 sync 失败。两类事件都会出现在 TUI 详情浮层和 `item show --json` 中。

## 跳到工作项的 Agent

`item focus`(TUI 中按 `f`)跳到正在处理工作项的地方:合并进行中时是收尾 Agent,审核进行中时是审核 Agent,否则是实现 Agent;有 Agent [启动时要你确认](#agent-启动时要你确认)时,先跳到它那里;其次是[在 Review 里等你](#agent-在-review-里等你)的 Agent。该 Agent 不在运行时,依次跳到它所在的标签页和工作区;工作区也已关闭但 worktree 还在时,重新打开 worktree。没有地方可跳时会说明原因,例如工作项还没有启动,worktree 已在合并后删除,或 Agent 在[另一个 Herdr 会话](#多个-herdr-会话)里。

Agent 在另一台机器上时,会请那台机器跳到它,你再到 Herdr 里选择那台机器,见[跳到另一台机器上的 Agent](machines.zh-CN.md#跳到另一台机器上的-agent)。

## 工作项怎样跟随 Agent

`sync` 会把 Agent 状态映射到已关联工作项:`working → In Progress`、`blocked → Blocked (by agent)`、`done`/`idle → Review`(idle 只有经过一小段宽限期后才算数,以免把 `start` 之后最初的 idle 状态误判为运行结束)。已关联工作项对应的 Agent 或窗格消失时,也会回到 Review。这两种情况都会标明没有[完工报告](review-and-merge.zh-CN.md#完工报告completion-report)。人工设置的阻塞不会被自动清除。

Agent 的状态一变就会进入看板,不管看板是否打开:Herdr 会在这时运行插件的事件钩子。与任何看板都无关的 Agent 不会产生写入。如果 Agent 在宽限期内变为 idle,钩子会等宽限期结束再处理。刚启动不久就停下的审核者或收尾 Agent 也一样,宽限期一到它就再看一次。Agent 在等校验或自己运行的测试时,钩子不会一起等,因此不占用 Herdr 的插件命令名额。校验或测试结束后,由结束它的进程安排看板在 Agent 算作停下时再同步一次,所以没有事件、后台定时任务或实时连接时,看板也会跟着更新。正在工作的 Agent 的窗格被关闭时,Herdr 不会报告状态变化,要到下一次 sync 或 TUI 刷新才会发现。

Agent 在后台启动 [`item check`](review-and-merge.zh-CN.md#item-check),结束这一轮、等校验跑完,不算停下。工作项留在 In Progress,卡片和详情写`校验中`,`standup` 写 `checking`,而不是 Herdr 报告的状态;校验还在[校验队列](review-and-merge.zh-CN.md#校验队列check-queue)里等时,写的是`排队中`和 `queued`。校验结束后,Agent 有一分钟接着做;到那时仍然停着,工作项才像上面说的那样进入 Review。校验是 Agent 启动的还是你启动的,都一样。校验的进程被杀或电脑重启,也算校验结束。校验期间 Agent 退出时,工作项仍然马上进入 Review;Agent 等待审批时,工作项仍然是 Blocked。

<a id="item-test"></a>Agent 在后台等别的命令(例如很长的测量)时也一样,只要它按任务简报说的这样运行:

```bash
herdr-scrum --board demo item test S-1 -- ./measure.sh
```

- 命令结束之前,看板写的是 `working`。结束后有一分钟接着做,以及进程被杀、Agent 退出、等待审批时怎么算,都和校验相同。
- 输出和退出码就是那条命令的。命令无论如何都会运行:看板记录不了时(例如工作项已经在 Review),Agent 结束这一轮就算停下,和不用 `item test` 时一样。
- 命令算多久由 `[agent_tests] max_mins` 决定(默认 60 分钟,可以设 1 到 1440),审核者和收尾 Agent 的测试也一样。超过之后,就不再让工作项留在 In Progress,命令本身继续运行。按运行这条命令的那台机器自己的设置算;已经在跑的命令按读到的当前设置算,不用重启。窗格里的其他进程(例如 Agent 忘了关的服务器)从来不算:看板分不清 Agent 是不是在等它。

用 `item move KEY in-progress`、`item unblock` 或 `item rework` 把工作项交回给它的 Agent 后,工作项会留在 In Progress,直到 Agent 处理过它并停下,即使 Agent 在交回之前就已经停下。如果 Agent 这时正在等待审批(Waiting for Approval),工作项会变为 Blocked,命令也会说明。

工作项的 Agent 也可能在[另一台机器](machines.zh-CN.md#agent-在另一台机器上工作时)上。这时由那台机器说明它的状态,主机上的 `sync` 不会改动这个工作项。

### Agent 在 Review 里等你

Review 里的工作项可能有还在工作的实现 Agent、审核者和收尾 Agent。其中任何一个停下来等你(Waiting for Approval)时,工作项就出现在 Blocked 列,和 In Progress 的一样。卡片写明是哪种 Agent 在等、按哪个键跳过去,例如 `⚠ 等你确认：审核者（f）`。有几个同时在等时,写等得最久的那个。

你回答以后,工作项回到 Review,从原来的地方接着做:校验、审核、你的接受和它在[合并队列](review-and-merge.zh-CN.md#一次只合并一项)里的位置都和之前一样。Agent 停下或退出时也这样;工作项还在 Blocked 时,Agent 直接交出结果也照样算数。Review 里能做的操作这期间都能做,例如取消审核或合并。

`u` 和 `item unblock` 在这里只说明 Agent 在哪里,因为只有回答才能让它继续。你或 Agent 写明原因阻塞工作项是另一回事:工作项会离开 Review,一直是 Blocked,直到有人解除。

`item list --status blocked`、`item show` 和 `standup` 都把这样的工作项算作受阻,`item list --status review` 里没有它。加 `--json` 时,`waiting` 写明是哪个 Agent。所有按状态显示工作项的地方都像看板一样按所在列显示,例如 `sprint review`、`retro write`、`export` 以及命令输出的消息。备份保留的是状态本身,不含这份等待。

## Agent 做到了第几步

任务简报会让 Agent 在开始时把工作分成 3 到 8 步,每做完一步就报告做完了几步:

```bash
herdr-scrum item steps S-1 0/5      # 分成五步,还没有做完任何一步
herdr-scrum item steps S-1 2/5
```

详情里随后会显示 `步骤: 2/5`,`item show` 里是 `steps: 2/5`,卡片上有[进度条](board.zh-CN.md#卡片)。这是 Agent 自己说的:它不是点数,也不是验收标准,看板不会核对。总步数可以是 1 到 99,中途可以改,做完的步数也可以比之前少。

只有 In Progress 的工作项可以报告步骤,报告不会写进工作项历史。如果工作项只是因为它的 Agent 要等你批准这条命令而 Blocked,报告会成功,工作项也回到 In Progress。每一轮工作开始时都没有步骤,所以启动工作项、[退回返工](review-and-merge.zh-CN.md#返工rework)、重新打开和移回 Ready 都会清掉它们,阻塞则不会。返工消息会让 Agent 重新报告。

这台电脑[替另一台机器](#来自另一台机器的工作项)处理的工作项也一样报告,那台机器的看板上[也会显示](machines.zh-CN.md#agent-在另一台机器上工作时)。

## Agent 留在后台的程序

Agent 可能在后台启动了一个服务或一条很久才结束的命令,然后忘了它。看板结束 Agent 时,会把这些程序也一起结束:

- [收回工作项](machines.zh-CN.md#收回工作项)时,在 Agent 所在的那台电脑上
- 取消工作项时
- 工作项 Done、清理它的标签页时
- 看板关闭审核 Agent 或收尾 Agent 的标签页时,只结束它自己启动的程序。工作项的 Agent 启动的继续运行。

工作项在 Review 时,它的 Agent 启动的程序都继续运行:它可能特意留着一个服务给你试用。看板没有关闭 Agent 的窗格时也什么都不结束,例如你就在它的工作区里取消工作项,或在里面开了自己的标签页。

看板先请程序自己结束(`SIGTERM`),五秒后还在运行的就强行结束。这在后台进行,看板和命令都不会等它,也不会因此失败。之后工作项的历史会写明结束了什么,例如`已结束 Agent 留下的程序：node (1), yes (32)`。

**你自己的程序继续运行**,在工作项的 worktree 里的也一样。所以只有能确定是这个 Agent 启动的程序才会结束:它来自 Agent 的窗格,或者环境变量里有这个窗格的编号,或者是由这样的程序启动的、和它一起启动的。只凭程序在哪个目录里工作,从来不算确定。其他 Agent、它们的校验和看板自己运行的进程都不会动。

下面这些也继续运行,看板会告诉你是哪些,并写明进程编号:

- 在工作项的第一个 Agent 启动以后、在它的 worktree 里开始运行、没有终端,但可能属于你的程序。在 macOS 上也包括 `sleep`、`yes` 这样的系统程序,只要它们和 Agent 启动的其他程序没有关联:系统不说明它们是从哪里启动的。
- 别人可能也在用的程序,例如 `tmux`、`ssh-agent` 或 Docker
- 你手动把工作项关联到一个窗格之前,那里就已经在运行的程序
- 连系统也结束不了的程序

它们写在工作项的历史里。看板开着时,状态行会提示一次;开启了[通知](facilitator-and-notifications.zh-CN.md#通知)时,还会收到一条通知。要结束这样的程序,用它的进程编号运行 `kill`。

## 多个 Herdr 会话

同步只判断它所在 Herdr 会话里的 Agent。如果工作项的 Agent 是在另一个会话里启动的,工作项和它的自动审核会保持原样,直到那个会话里有同步运行。Reviewer 和 Finalizer 也一样,它们可以和工作项的 Agent 不在同一个会话里:你在哪个会话里启动,它们就属于哪个会话。看板会显示所有工作项的状态。工作项的 Agent 此刻在做什么(例如卡片上的`工作中`)只有它自己的会话知道,在别的会话里,卡片、详情和站会都不显示它的状态。只有当一个会话[已经结束](#会话结束以后)时,才由别的会话照看它的工作项。

在[合并队列](review-and-merge.zh-CN.md#一次只合并一项)里的工作项,轮到时在它所属的会话里合并,由那里的下一次同步开始。如果两分钟内没有同步,后面的工作项先合并;它保留自己的位置,等它的会话里有同步时再开始。在[启动队列](#排队启动)里的工作项按同样的规则在你排队时所在的会话里启动。那个会话已经结束时,两种队列都不用等它:轮到这一项时,由最先发现的会话合并或启动它。[由其他机器来做](machines.zh-CN.md#给其他机器的工作项排队)的工作项不属于这里的任何会话。

每个会话都从 1 开始给工作区、标签页和窗格编号,所以工作项在另一个会话里的东西不会被碰:在这里完成、取消、归档、转移工作项,取消它的关联,或关闭它所在的冲刺时,它的标签页保持打开,也不写徽章,并有一行提示(例如 `the tab of S-1 stays open in the Herdr session work`)说明要到哪个会话里关闭。自动审核接受或退回这样的工作项时,这行提示写在它的标签页里,也作为 `tab_left_open` 事件留在工作项的历史和详情里。`item prompt` 和 `item focus` 只说明在哪个会话。`item start` 和 `item rework` 会在当前会话里启动新的 Agent,工作项从此属于当前会话;原来的 Agent 会继续运行,直到你停止它。`shared` 模式下,看板在每个会话里各有一个工作区。

在 Herdr 之外启动或关联的工作项,属于 `herdr` 命令在那里使用的会话:默认会话,或 `HERDR_SESSION` 指定的会话。

### 会话结束以后

会话结束后,它的 Agent、标签页和工作区都已经不在,由别的会话里的下一次同步照看它的工作项:

- 只差启动的事马上继续,由最先发现的会话来做:自动审核的检查和下一步,以及在队列里轮到的工作项。
- 连续大约两分钟都联系不上那个会话之后,它的 Agent 才算已经不在。更新 Herdr 也会让会话中断,但只有一会儿;在这之前恢复,就什么都不改变。否则结果和当前会话里的 Agent 退出时一样:In Progress 和因 Agent 而 Blocked 的工作项转到 Review,标明没有完工报告,并让出 In Progress 的名额;进行中的审核或合并中止。

你自己标记的阻塞保持不变。在 `item start` 或 `item rework` 为工作项启动新 Agent 之前,它仍然属于已经结束的会话,但看板不再叫你到那里去:不再提示标签页没有关闭,也不记录 `tab_left_open` 事件;`item prompt` 说明那个会话已经结束,并给出在当前会话里为工作项启动新 Agent 的命令;`item focus` 打开工作项的 worktree,没有 worktree 时说明为什么没有地方可跳。无法判断会话是否已经结束时(例如沙箱看不到 Herdr 的 socket),仍按会话还在处理。

### Herdr 重新启动以后

Herdr 会恢复你的工作区,编号、名字和里面的 Agent 都不变,其中的工作项照常继续。但是,你关掉的工作区的编号,会给下一个新开的工作区用。所以 Herdr 重新启动以后,或者更新 Herdr、把窗格交给新的服务以后,看板会先逐个确认记下的工作区还是不是原来那个。下面几条有一条成立就算是:

- 里面有 Agent 的名字或 Agent 会话是看板知道的。
- 它的名字和上次同步时一样,或者就是看板给它起的名字。Herdr 自己起的名字(例如目录名)不算。
- 里面有一个 shell 比记录还早,例如更新 Herdr 以后就是这样。

一条都不成立的工作区当作已经关闭,里面的标签页和 Agent 也一样,哪怕其实弄错了:宁可新开一个 Agent,也不把消息发给不相干的。Agent 原来在里面的工作项,按 Agent 已经退出处理:`item rework` 和 `item start` 会启动新的 Agent,`item focus` 打开它的 worktree(如果有),什么都不会发给现在用着这个编号的那一个。记下的编号会留着,前面加上 `gone:`,例如工作项详情里的 `pane=gone:w5:p1`。如果弄错了而你想保留原来的 Agent,用 `item link` 重新关联它。

你给工作区或 Agent 改了名字,看板从下一次同步起就知道。从还不会这样确认的旧版本更新上来时,看板也会这样确认一次。

工作项的 Agent 是不是原来那一个,还按另一套规则判断。关联或启动工作项时,看板会记下 Herdr 报告的 Agent 会话;当时还不知道的,由下一次同步补上。只有 Agent 在工作项的窗格里,或者它的会话就是记下的那个,才算同一个;只凭名字从来不算。后来用了原来那个名字或窗格的另一个 Agent 什么也收不到:`item prompt` 会说明原因,`item rework` 会启动新的 Agent 并说明原因。

停止工作项的 Agent 也按同样的规则:完成、取消或收回工作项,或者新的启动要停掉先前的 Agent 时,关掉的窗格只属于这样确认过的那个 Agent。改了名字的 Agent 仍然会在它现在所在的窗格被关掉;用了它的名字或窗格的另一个 Agent 不会被关。确认不了时不关任何窗格。没有记下 Agent 会话时,仍然按工作项的窗格判断;工作项没有窗格时按 Agent 的名字判断,和以前一样。

## Herdr 侧边栏里的徽章

`sync` 和 `badges` 会在每个已关联标签页的窗格上发布 `scrum_key`、`scrum_status`、`scrum_agent`、`scrum_points` 和 `scrum_sprint` 令牌。在共享模式下,改为由工作区本身携带汇总:`scrum_items`、`scrum_working`、`scrum_blocked` 和 `scrum_review`。在 per-item 与 worktree 模式下,工作项令牌留在其专用工作区上。Herdr 会拒绝带点的令牌键,因此名称使用下划线。把这些自定义令牌加入你的侧边栏配置,例如 `rows = [["state_icon", "workspace", "tab"], ["agent", "$scrum_status"]]`。`startup` 钩子会在服务重启后为每个看板重新应用徽章。

## Agent 技能

`skills/herdr-scrum/` 是一个可移植的 [Agent Skill][agent-skills],教编码 Agent 通过 CLI 操作看板:读取活跃冲刺、创建并认领工作项、[把需求拆成工作项](#让-agent-拆分工作)、报告阻塞、把完成的工作移到 Review,以及生成站会报告。它遵循与看板相同的规则——最重要的是,**Done 默认是人的决定**,除非看板启用 `review.auto_done`;独立审核 Agent 只回写结论,从不自己把工作项移到 Done。审核 Agent 和收尾 Agent 要做什么,写在它们收到的任务简报里,技能只指向那里。

用 [`skills` CLI][skills-cli] 安装它。该 CLI 会索引包含 `skills/<name>/SKILL.md` 的公开仓库,检测已安装的 Agent,并把技能链接到它们的目录中:

```bash
npx skills add maybewaityou/herdr-scrum --skill herdr-scrum
```

`skills add` 默认安装到项目中;加 `-g` 用于用户级目录。它默认建立链接而非复制(`--copy` 可复制)。支持的 Agent 包括 Claude Code、Codex、pi、oh-my-pi(omp)和 Antigravity。

该技能附带一个小型 `scripts/scrum.sh` 包装脚本。它会依次通过 `HERDR_SCRUM_BIN`、可选的 `.herdr-scrum-bin` 文件、`PATH`、检出目录的 `target/release/`,或已安装的 Herdr 插件(`~/.config/herdr/plugins/github-installations/<插件>/<安装>/checkout/target/release/herdr-scrum`)来查找 `herdr-scrum` 二进制,因此 Agent 无需把二进制放在 `PATH` 上。它从不运行当前目录下的 `./target/release/herdr-scrum`。

[agent-skills]: https://agentskills.io
[skills-cli]: https://skills.sh
