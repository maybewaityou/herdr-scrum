# 多台机器

[← README](../README.zh-CN.md) · [English](machines.md) | **简体中文**

你可以通过一个自己运行的小服务,把几台电脑连在一起。它叫同步服务,是单独的项目 `herdr-scrum-hub`,怎样运行见它的 README。

它显示哪些机器在线,并保证工作项只会[分配](commands.zh-CN.md#机器)给真实存在的机器。你也可以[共享看板](#共享看板),再[在其他机器上打开它](#在另一台机器上打开看板),那里会跟着显示每一处改动,仓库的克隆也会[得到最新的提交](#每台机器上的基础分支)。你还可以[在那里启动工作项](#在另一台机器上启动工作项)。没有共享的看板不会离开它所在的电脑。不用同步服务时,一切和以前一样,herdr-scrum 也不发送任何请求。

## 支持的系统

| 系统 | |
|---|---|
| macOS | 支持 |
| Linux | 支持,在后台运行的部分需要 systemd |
| Windows | 在 WSL 2 里使用,和 Linux 一样;还没有在真实的 Windows 电脑上试过 |

在 WSL 2 里要打开 systemd,在后台运行的部分需要它。把下面的内容写进 `/etc/wsl.conf`,在 Windows 里运行 `wsl --shutdown`,再重新打开这个发行版:

```ini
[boot]
systemd=true
```

Herdr、herdr-scrum 和你的 Agent 都装在 WSL 里,仓库也放在里面。

**每台机器都需要 Git 2.30 或更新的版本**,例如 Debian 11 自带的就可以。版本更旧时,来自其他机器的看板,它的[基础分支](#每台机器上的基础分支)可能跟不上,其余功能也没有试过。`herdr-scrum doctor` 会显示 Git 的版本,太旧时给出警告。

## 连接第一台机器

1. 在运行同步服务的电脑上,用它的命令 `first-machine` 登记第一台机器(用法见它的 README),得到一串连接码,以 `hsc1.` 开头。
2. 在第一台机器上运行下面的命令,粘贴连接码:

   ```bash
   herdr-scrum hub connect -
   ```

3. 再运行下面的命令。以前装过后台定时任务时不用运行:

   ```bash
   herdr-scrum watch install
   ```

   [后台定时任务](facilitator-and-notifications.zh-CN.md#后台定时任务)每分钟告诉同步服务这台电脑还在;没有它,其他机器会看到这台电脑离线。连接了同步服务以后,这条命令还会装上[实时连接](facilitator-and-notifications.zh-CN.md#实时连接),其他机器的变化几秒内就会到达这里。如果定时任务是先装好的,`hub connect` 刚才已经装上实时连接,并且说明了这一点。

也可以用 `hub connect CODE`,但连接码会留在 shell 历史里。写 `-` 时从标准输入读,也可以来自管道,例如 `pbpaste |`。

第一台机器会生成一把密钥,以后机器之间互相发送的内容都用它签名。只有这台机器能添加和移除其他机器。如果它丢了,用 `first-machine --replace` 重新登记一台,同步服务就不再接受原来那台。新的那台密钥不同,所以要对其他每台机器重新运行 `hub revoke` 和 `hub invite`。

## 添加另一台机器

在第一台机器上运行。名称由 1 到 32 个小写字母、数字或连字符组成:

```bash
herdr-scrum hub invite mini
```

它会输出 `mini` 的连接码。**连接码等于一把钥匙**:谁拿到它,谁就能以 `mini` 的身份连接。它只显示这一次,请用别人看不到的方式传过去,例如密码管理器,用完不要保留。`herdr-scrum hub invite mini | pbcopy` 可以直接放进剪贴板,不显示出来。

在另一台电脑上运行 `herdr-scrum hub connect -`,粘贴连接码,再像上面那样运行 `herdr-scrum watch install`。如果连接码丢了,先运行 `hub revoke mini`,再重新邀请。

## 查看机器

```console
$ herdr-scrum hub status
hub: https://hub.example.com
  this computer: mac
  live connection: on for 3h
  messages: all sent
  machines:
    air   macos-aarch64  0.4.0  online
          no live connection for 3h, so it is up to a minute late; run `herdr-scrum watch install` on air
    mac   macos-aarch64  0.4.0  this computer
    mini  macos-aarch64  0.4.0  offline 12m
    vps   -              -      not connected yet
```

- 同步服务两分半钟没有收到一台机器的消息,就认为它离线。它上面的 Agent 可能还在工作。
- 在线但没有[实时连接](facilitator-and-notifications.zh-CN.md#实时连接)的机器,每分钟才询问一次同步服务。所以它最多晚一分钟显示变化,你在那里启动的工作项也开始得晚一些。这种情况持续两分钟以后,`hub status`、`doctor` 和看板上的 `M` 会说明。更新插件时连接会断开十几秒,这不会提示。在那台机器上运行 `herdr-scrum watch install`;之后仍然晚的话,那里的 `watch status` 会说明原因。旧版本的同步服务不知道谁有实时连接,这时什么都不提示。
- `hub status` 当场询问同步服务。看板显示的是这台电脑最近一次得到的结果:有实时连接时最多晚几秒,只有后台定时任务时最多晚一分钟。超过两分半钟没有新结果时,显示`未知`。
- `live connection` 一行说明这台电脑从什么时候起连着(`on`)或断开(`down`),或者没有程序在保持连接(`off`)。它下面一行是最近一次出的问题,这个问题可能已经过去。
- `messages` 一行说明这台电脑的[消息](#机器之间的消息)是否都已交给同步服务。
- 你让它[离开](#带走一台机器)的机器,下面有一行 `away since`。
- `--json` 给程序提供同样的内容。两种输出都不包含令牌和密钥。

## 分配工作项

这台电脑连接以后,无论用 CLI、看板还是计划,工作项都只能分配给同步服务上登记过的机器。

- 在看板上按 `M`,会列出你的所有机器,并说明哪些在线,以及其中哪些[最多晚一分钟](#查看机器)。
- 分配给这台电脑的工作项可以在这里启动,和没有分配时一样。分配给另一台机器的,会[在那里启动](#在另一台机器上启动工作项)。
- 以前分配给其他名称的工作项保持不变,在卡片、详情、`item show` 和 `item list` 里会注明没有登记(`not registered`)。你撤销一台机器以后,它的工作项也是这样。
- Agent 可以[把需求拆成工作项](working-with-agents.zh-CN.md#让-agent-拆分工作),并为每一项建议一台机器,全部由你确认一次。

### 哪些机器接新的工作项

在主机的 `config.toml` 里可以逐台设置,名称是机器在同步服务上的名称:

```toml
[machines.next-m6]
priority = 1      # 1 最先,5 最后;不写是 3

[machines.next-m4]
max_difficulty = "medium"   # 只接受中等和简单的;不写就都接受

[machines.cyber-arch]
assign = false    # 不在这台机器上启动新的工作项
```

**`assign = false`** 让一台机器一直不接新的工作项。只是暂时不在时,改为[让它离开](#带走一台机器)。

- 无论用 CLI、看板还是计划,都不能把工作项分配给它,也不能在那里启动。拒绝时会写明是哪一项设置。以前分配给它的工作项保持不变,直到你换一台机器。
- 在[启动队列](#给其他机器的工作项排队)里等它的工作项会离开队列,轮到你处理。
- 之前已经派过去的不受影响:那里的 Agent 可以做完并报告,你可以[退回返工](#退回返工),也可以[收回](#收回工作项)。
- 写这台电脑自己的名称时,管的是你在这里启动的工作项,没有分配给任何机器的也算。这样的工作项排队时,由[其他机器来做](#由队列选机器)。别的主机派给这台电脑的照常启动,那由那台主机的设置决定。

**`priority`** 决定[由队列选机器](#由队列选机器)时哪台优先。只要有一台机器写了 `priority`(写 `priority = 3` 也算),没有分配机器的工作项排队时就都由队列选。

**`max_difficulty`** 是一台机器的难度上限,写 `easy`、`medium` 或 `hard`。它接受这个[难度](commands.zh-CN.md#难度)和更简单的工作项。没有标明难度的按中等看待。

- [由队列选机器](#由队列选机器)时,只从接受这一项的机器里选,别的机器 `priority` 再靠前也不选。
- 你自己指定机器时,不管用 CLI、看板还是计划,更难的工作项都会被拒绝,在那里启动也一样:`S-7 is hard, and next-m4 only takes items up to medium`。可以改工作项的难度或这项设置,也可以换一台机器。
- 写这台电脑自己的名称时,更难的工作项不在这里启动。没有分配给任何机器的,排队以后[由队列选](#由队列选机器)一台接受它的机器,不写 `priority` 也一样。不排队直接启动,或者看板没有共享时,会被拒绝。
- 改了难度或设置以后,在启动队列里等着的工作项,如果它的机器不再接受它,或者看板的机器都不接受,就离开队列,轮到你处理。没有机器接受的工作项,一开始就不能排队。
- 改难度时,如果工作项超过了它那台机器的上限,修改照样保存,但会有一条警告,写明是哪台机器、上限是多少:它不能在那里启动。CLI(包括 `plan --dry-run` 与它的 `--json`)、看板和冲刺规划器预览都会提醒,已经启动的不提醒。
- 已经在一台机器上做的不受影响,做到后来发现更难也一样,返工也仍然回到那里。

和默认值不同的设置,在 `hub status`、`doctor` 和按 `M` 出现的列表里都看得到,例如 `priority 1`、`up to medium`、`no new items`(看板上是 `P1`、「难度上限：中等」、「不分配」)。`hub status` 和 `doctor` 还会写明一台机器离线多久以后[转交工作项](#机器离线太久时)。配置里写了同步服务不认识的名称时,`doctor` 会提醒。一台机器上最多几项 In Progress 是另一项设置:[`[wip_limits.machines]`](sprints.zh-CN.md#容量与-wip-上限)。

### 机器离线时

一台机器离线时,正在它上面进行(In Progress)或阻塞(Blocked)的工作项,卡片上会显示离线了多久:`▣ mini · 离线 5分钟`。超过 30 分钟后,状态行也会列出这台机器和这些工作项,例如 `mini 离线 42分钟：S-12, S-14`,在启动队列里[等它](#给其他机器的工作项排队)的也算在内;开启了 [Facilitator](facilitator-and-notifications.zh-CN.md#facilitator推动者) 时,它还会提醒你一次。机器恢复后几秒内,这些显示就会消失。

- 其他都不变:工作项的状态和分配保持原样,照常计入那台机器的[上限](sprints.zh-CN.md#容量与-wip-上限),也不会因此轮到你。
- 要让其他机器接着做这些工作项,[让那台机器离开](#带走一台机器)。也可以设成过一段时间[自动转交](#机器离线太久时)。
- 这台电脑自己连不上同步服务时,不知道哪些机器离线。两分半钟以后,它不再显示离线,也不提醒。

### Agent 在另一台机器上工作时

Agent [在另一台机器上](#让-agent-在另一台机器上工作)的工作项,在主机的看板上和 Agent 就在本机的一样显示。Agent 的状态一变,或者它运行了 `item block`、`item unblock`,那台机器就会告诉主机。两台电脑都有[实时连接](facilitator-and-notifications.zh-CN.md#实时连接)时只要几秒,没有时需要一两分钟。

- 工作项按同样的规则[跟随 Agent](working-with-agents.zh-CN.md#工作项怎样跟随-agent)。卡片、详情、`standup` 和[轮到你的数量](board.zh-CN.md#轮到你)都以此为准。
- 那里的 Agent 需要你时,通知会写明在哪台机器上:`S-12 needs you: its agent on mini is Waiting for Approval`;它运行了 `item block` 时是 `S-12 needs you: blocked (on mini) · which key?`。[Facilitator](facilitator-and-notifications.zh-CN.md#facilitator推动者) 的提醒也一样,每日站会里写作 `S-12 (blocked, on mini)`。要到那台机器的 Herdr 里答复它。在主机上就能处理的事(例如合并失败)不写机器;[收回](#收回工作项)以后的工作项也不再写。
- 只以那台机器说的为准。主机的 Herdr 里没有这个 Agent,不说明任何问题。那台机器说 Agent 已经退出时,工作项才会进入 Review,并标明没有完工报告。
- 那里的 Agent 在等工作项的校验时,主机的看板上写`工作中`:只有那台机器知道校验在运行,还是在那里[排队](review-and-merge.zh-CN.md#校验队列check-queue)。
- 那台机器离线时,工作项保持原样。它一恢复,工作项就会跟上那里发生的事。迟到的消息不会推翻更晚的消息。

## 共享看板

```bash
herdr-scrum boards share          # 当前仓库的看板,也可以写明:share demo
herdr-scrum boards unshare
```

在哪台电脑上共享,哪台就是这块看板的主机:看板留在那里,也只能在那里修改,其他机器看到的是副本。`boards`、[标题栏](board.zh-CN.md#标题栏)和[所有看板](board.zh-CN.md#所有看板)的列表会标明哪些看板已共享。

- 同步服务会得到看板的名称和仓库的第一个提交,其他机器以后靠这个提交找到自己的那份克隆。所以看板要有仓库,仓库里要有提交,浅克隆也不行。
- 同名的看板只能由你的一台机器共享。
- 用 `boards rename` 改名以后,再运行一次 `boards share`,同步服务才会得到新名称。

**副本里有什么。** 这块看板的全部内容:工作项的文字和历史、评论、报告、审核、冲刺,以及仓库和 worktree 的路径。里面没有你的其他看板,没有仓库里的文件,也没有审核和合并时 Agent 用来提交结果的令牌。副本带有签名,被人改过时其他机器会发现;但它没有加密,运行同步服务的人能看到内容。[基础分支](#每台机器上的基础分支)的提交也一样:有其他机器加入这块看板以后,同步服务就会得到它们。

**什么时候发送。** 只有其他机器正开着这块看板,或者最近两分半钟内[用命令读过它](#在另一台机器上打开看板),而且看板在上一份副本之后有变化时才发送。有[实时连接](facilitator-and-notifications.zh-CN.md#实时连接)时,改动几秒内就会发出,两份副本至少相隔两秒。发送一份用了很久时,从它开始到下一份开始,至少隔所用时间的四倍,这样副本不会占满很慢的网络。没有实时连接时,由后台定时任务每分钟发送一次。看板和命令从不等它们。

有人在看而看板没有变化时,这台电脑大约每两秒确认一次:上一份副本仍是最新的。每块看板只是一次很小的请求,很多看板同时打开着时会隔得更久。

**网络很慢的机器。** 有了更新的副本以后,同步服务把换下来的那份再保留 5 分钟。所以机器可以先取完手上这份,再取最新的,跳过中间的。旧版的同步服务会马上删除换下来的副本。为了照顾网络慢的机器,很大的看板(副本超过 512 KB)的改动这时偶尔要最多一分钟才到达其他机器。更新同步服务以后就不会了。

**没有送到时。** 标题栏显示`已共享，副本没有送到`,`hub status` 说明原因:

```console
  shared boards:
    demo  last copy 12m ago
          WARNING 40s ago: the hub did not answer in time; check the network and whether the hub runs
```

这台电脑会自己再试,而且只发送副本里还缺的部分。

**不想再共享时。** `boards unshare` 让同步服务删除它的副本。同步服务没有回答时,看板仍是共享的,命令会说明。[删除看板](commands.zh-CN.md#删除看板)之前要先这样做,否则会被拒绝;运行 `hub disconnect` 之前也要先这样做,因为它只在这台电脑上结束共享,同步服务会一直保留副本,直到你撤销这台机器。

## 机器之间的消息

关于共享看板,一台机器要告诉另一台的事,都作为消息经过同步服务。这些都自动进行,没有命令会等它。只有[跳到另一台机器上的 Agent](#跳到另一台机器上的-agent) 不同:它会等回答,30 秒没有等到就作废,不会以后再送到。

- **不会丢。** 消息先存在数据库里,直到同步服务收下;同步服务再保存到另一台机器收下为止,最多 30 天。其中一方没有运行时,消息会等着,以后按原来的次序送到。
- **不会重复生效**,即使电脑在处理到一半时关机。
- **优先发送。** 有[实时连接](facilitator-and-notifications.zh-CN.md#实时连接)时几秒内送到,正在发送很大的看板副本时也一样;没有它时,需要一两分钟。暂时处理不了的消息,只会让同一个工作项后面的消息等待。
- **都有签名。** 途中被改过的或伪造的消息会被丢弃,并[通知你一次](facilitator-and-notifications.zh-CN.md#通知)。

`hub status` 显示还有几条没有交给同步服务,以及收发消息时最近一次出的问题。这个问题可能已经过去:

```console
  messages: 3 not sent yet, the oldest for 5m
    last problem, 40s ago: the message `has` is not sent yet: the hub did not answer in time; check the network and whether the hub runs
```

## 在另一台机器上打开看板

另一台电脑[连接](#添加另一台机器)以后,在它上面同一个仓库的克隆里运行:

```bash
herdr-scrum boards join           # 也可以写明看板:join demo
herdr-scrum boards leave
```

以后在那里按快捷键,打开的就是共享的看板。标题栏写明它属于哪台主机、内容有多新:

```text
只读 · 主机 mac · 3 秒前
只读 · 主机 mac 离线 5分钟 · 内容截至 14:02
```

- 看板靠仓库的第一个提交来找,和目录叫什么无关。在别的仓库里会被拒绝;在浅克隆里也会,要先在那里运行 `git fetch --unshallow`。
- 这个仓库在这台电脑上已经有工作项时也会被拒绝,否则你就看不到它们了。命令会说明有几项,以及怎样腾出位置:归档或删除那块看板,或者把工作项转到别的看板。[从主机派发来的](#让-agent-在另一台机器上工作)工作项不算在内。
- `boards leave` 删除副本,恢复原来的样子。主机还在等的 Agent 不会再启动。

**在那里能做什么。** 什么都能看:详情、历史、过滤、泳道、报表和图表。会改动内容的按键和命令都会被拒绝,并说明要到哪台机器上去做。只读取的命令,例如 `item list`、`item show`、`standup` 和 `report`,会先取最新的副本再读。`f` 和 `item focus` 会跳到派发到这台电脑的工作项的 Agent;其他工作项的 Agent,它们会[请那台机器跳过去](#跳到另一台机器上的-agent)。副本里记的 Herdr 编号属于主机,在这里从不用来跳转。

**在那里不会发生什么。** Agent、审核、合并和队列、冲刺到期、通知、提醒和备份,都只由主机负责。只有[替主机工作的](#让-agent-在另一台机器上工作) Agent 会在那里运行。按键、语言、颜色和 WIP 上限用的是你面前这台电脑的设置。

**内容有多新。** 看板打开着时,主机上的改动几秒内就会出现,选中的位置和打开的内容不变。标题栏里的时间是最近一次改动的时间,所以看板没有动静时,显示几小时前也是正常的。要做到这一点,两台电脑都要有[实时连接](facilitator-and-notifications.zh-CN.md#实时连接)。只有后台定时任务时,改动要一两分钟才到。这台电脑两者都没有时,标题栏显示`内容不会更新`。这两种情况下,状态行都会说明该运行什么。

**命令读到的有多新。** 不需要开着看板:读取看板的命令和 `boards` 都会先询问同步服务,再等主机在这之后检查一次看板:主机要么交来新的副本,要么确认上一份仍是最新的。主机大约每两秒检查一次,所以每个命令大约多用这么久,最多 3 秒。命令在标准错误输出里说明你看到的是最新的内容,也就是命令开始之前的改动全都在内:

```text
note: this is board demo of mac, up to date: nothing has changed there since 14:02 (3m ago); it can only be changed there
```

还是只到某个时间为止,以及为什么:

```text
note: this is board demo of mac only as of 14:02 (3m ago); it can only be changed there
warning: there may be newer changes: mac has been offline for 5m
```

主机离线或者连不上同步服务时,命令不会等。主机正忙时可能超过 3 秒,这时再运行一次命令。主机没有实时连接时每分钟才检查一次,警告里会说明。操作自己的看板的命令从不询问同步服务。

主机或同步服务是还不会确认副本的旧版本时,命令等 3 秒没有新的副本,就把手上这份当作最新的;这台电脑最近两分半钟内看过时,就不用等。主机很忙时这可能是错的,所以两边都要[更新](updating.zh-CN.md)。

**没有新内容到达时。** 看板继续显示最近的一份副本,并写明截至什么时候。主机离线或者连不上同步服务时,恢复以后会自己跟上。损坏的、比手上更旧的、不是主机签名的副本,都不会采用。

**版本不同时。** 较旧的 herdr-scrum 发来的副本可以打开,主机不受影响。较新的打不开:看板会说明两边的版本,[更新](updating.zh-CN.md)这台电脑以后就能继续。

## 每台机器上的基础分支

一台机器[打开共享看板](#在另一台机器上打开看板)以后,主机的[基础分支](working-with-agents.zh-CN.md#基础分支)上每个新提交都会送到它的克隆里:包括合并工作项产生的提交,也包括你自己在主机上做的提交。那里的同名分支随后前进到同一个提交,停在这个分支上的检出,文件也一起更新。

这些都自动进行。两台电脑都有[实时连接](facilitator-and-notifications.zh-CN.md#实时连接)时,几秒内就会完成,否则需要几分钟。关过机的机器会一次补齐缺少的全部提交。这个过程不会从 GitHub 获取,也不会推送到 GitHub。

**不会覆盖你的内容。** 遇到下面的情况,另一台机器上的分支保持原样:

- 停在这个分支上的检出有未提交的改动,或者有未跟踪的文件占着新文件的位置。[`git status` 不显示的改动](#hidden-changes)也算在内;
- 这个分支上有没做完的 merge、rebase 或 cherry-pick;
- 它有主机上没有的提交;
- 主机改写了历史,它的一些提交已经不在主机的分支上;
- 那里没有这个分支。

提交还是会送到。以 `main` 分支为例,它们在 `hub/main`,你可以查看,也可以自己合并。没有东西挡着以后,分支一分钟内就会跟上;也可以运行下面的命令让它立刻跟上,命令还会说明是什么挡住了:

```bash
herdr-scrum hub follow            # 也可以写明看板:hub follow demo
```

历史被改写以后,保留什么由你决定。`git log hub/main..main` 列出只在这台机器上的提交。如果都不需要了,就在 `main` 上运行 `git reset --keep hub/main`。其中有几个是你自己的提交,几个月以后 `hub status` 仍然说得准,那时 Git 早已忘了 `hub/main` 以前在哪里。

<a id="hidden-changes"></a>**`git status` 不显示的改动。** 你用 `git update-index --skip-worktree` 或 `--assume-unchanged` 藏起了一个文件时,你对它的改动会保留;只要主机没有改这个文件,分支照常跟上。主机也改了它,分支就保持原样,原因里会写明是哪个文件。`git ls-files -v` 用 `S` 或小写字母标出这样的文件。想让分支跟上,先让 Git 重新显示这个文件,再提交、贮藏或撤销你的改动:

```bash
git update-index --no-skip-worktree config.local
git update-index --no-assume-unchanged config.local
```

**文件写到一半失败时,**例如磁盘满了,或者 Git LFS 断了网,所有内容都会恢复原样,一分钟后再试。你在这期间改的内容不会动。如果有文件连恢复也失败了,原因里会说明那不是你的改动,并给出用 `git stash` 把它们收起来的命令。暂存区里已经删除了其中某个文件时,这条命令也能用;文件名里有空格时也一样。

<a id="interrupted"></a>**写文件时进程被结束,**或者电脑关机、断电,下一次会先把写了一半的内容恢复原样,再照常跟上,你不用做任何事。在那之前,Git 可能因为 `index.lock` 存在而拒绝在这个检出里提交。

- 中断以后你改过的文件保持原样。原因里会列出它们,因为其中可能也有新版本的内容。提交、贮藏或撤销这些改动以后,分支就会跟上。
- 如果你在这期间去了别的提交,旧文件不会写到那里。原因里会列出新版本留下的文件;你在那期间改过的文件不算在内,它们仍是你未提交的改动。
- 正在做什么,记在这个检出的 Git 目录里的 `scrum-follow` 文件中,做完就删除。这个文件损坏或来自别的版本时,什么都不会恢复,原因里会写明。
- Git 目录里的 `scrum-half-written-<提交>` 和 `scrum-interrupted-<提交>` 文件记着某个提交留下的内容。分支跟上以后,其他提交留下的会被删掉;停在当前提交、文件仍然不同的那一份保留。
- 进程被结束的那一次还可能在 `.git/objects` 里留下 `tmp_objdir-scrum-*` 目录。等它超过一天、已经没有进程在用它时,下一次跟上就会把它删掉,不用等 `git gc`。更新的目录会留着,因为本程序可能刚建好它还没来得及上锁,旧版本的程序也不加锁就在用它;别的目录不动。

**Git 卡住时。** 为了更新分支,要先让 Git 锁住它。Git 10 秒没有回答就不再等它;`hub follow` 和 `hub status` 会写明原因,一分钟后再试。随后会请它结束:还持有锁的 Git 还会多等最多 60 秒来清掉自己的锁,机器很忙时可能要这么久,过了才强杀;如果只能强杀,Git 确认过属于本次更新的锁会删掉:分支锁、检出停在这个分支时的 `HEAD.lock`,以及使用 reftable 引用的仓库里的 `reftable/tables.list.lock`(链接工作树里也有一把)。别的进程的锁不动。万一本次更新自己的锁还是留下了,例如 Git 还没回答 `prepare` 就被强杀,确认没有 Git 在运行后可以手动删掉:检出 Git 目录里的 `HEAD.lock`、`refs/heads/` 里的分支锁文件,或者公共 Git 目录和链接工作树 Git 目录里的 `reftable/tables.list.lock`。只有分支还在原来的提交上时,才会恢复旧文件。如果分支其实已经有了新的提交,新文件就留着,你在它们之后又提交了内容时也一样。如果分支在别的地方,新文件也留着,原因里会写明分支在哪里、这些文件来自哪个提交。

有时一次更新本来就很久,例如在等同一个仓库里的合并,或者 Git LFS 很慢。它结束以前,别的更新都开始不了,所以超过 3 分钟时,`hub status` 会写明是哪个进程、怎样结束它。结束它没有坏处:[下一次会收拾好](#interrupted)。

**每台机器到了哪里。** 在主机上,`hub status` 按各台机器告诉它的情况,列出所有加入了这块看板的机器,`--json` 里也有同样的内容。分支没有跟上时,它会写明是哪台机器、哪个分支、落后多少、为什么没有跟上以及在那台机器上该怎么做;这些由机器发来的代码翻译而来:

```console
  shared boards:
    demo  last copy 12m ago
          main on air: up to date
          main on mini: 1 commit behind; the checkout has uncommitted changes: /Users/me/demo has uncommitted changes; commit, stash or undo them on mini
```

`hub status --json` 有 `behind`,以及 `not_followed` 里的 `branch`、`code`、`reason` 和 `advice`;分支已经跟上、或者对方是旧版本、没有说明原因时,`not_followed` 是 `null`。这时仍显示原来的提示 main on mini: 1 commit behind; what it lacks has arrived, but the branch stays as it is, and `herdr-scrum hub status` on mini says why,需要到那台机器上查看。看板上按 `M` 出现的列表会显示 `main 没有跟上`,并用看板的语言显示同样的原因和做法。旧版本的主机会忽略这个原因,显示的内容和以前一样。原因只有一行,`--json` 和按 `M` 出现的列表里也一样。每次尝试都可能不同的临时目录(`tmp_objdir-scrum-*`)不会写进原因,所以同一个故障只会发给主机一次。

加入看板的机器自己也显示原因:

```console
  joined boards:
    demo  on mac, as of 14:02
          main is 1 commit behind and stays as it is: /Users/me/demo has uncommitted changes; what has arrived is at hub/main
```

- 是哪个分支,由主机的设置决定。没有设置 `base_branch` 时,就是主检出当前所在的分支;如果你会在主检出里切换分支,最好设置它。
- 提交只从主机送往其他机器。你在其他机器的这个分支上做的提交,会留在那里。
- 一次最多送 64 MB。缺少的提交超过这个大小时,先在那台机器上用 Git 获取,再运行一次 `boards join`,主机就会知道那里现在有什么。

## 让 Agent 在另一台机器上工作

主机可以把工作项派发给[加入了这块看板](#在另一台机器上打开看板)的电脑。那台电脑会自己启动 Agent,告诉主机有没有启动成功,之后也会告诉主机 [Agent 的状态](#agent-在另一台机器上工作时)。审核、合并和标记完成仍然由主机负责。

### 先准备好那台电脑

在一台电脑收到第一个工作项之前,确认它有:

- **仓库的克隆**,并在里面运行过 `boards join`。它不必是最新的。
- **你在 Git 里的姓名和邮箱**,即 `git config --global user.name` 和 `user.email`。没有它们,Agent 在那里就无法提交,或者会用不属于你的名字提交。
- **Agent**,已经安装并登录。请自己先在那里启动一次,有些 Agent 第一次会问一些问题。
- **开着的 Herdr**,而且是你运行 `herdr-scrum watch install` 时所在的那个会话。不管还开着哪些会话,Agent 都在这个会话里启动。
- **它自己的 [`[agent_args]`](working-with-agents.zh-CN.md#agent-类型与参数)。** 主机的参数从不发送。没有跳过确认的参数时,Agent 遇到第一个问题就会停下,等人到那台电脑前答复。
- **Git 忽略、但工作需要的文件**,例如 `.env`。把它们放进那里的克隆,并写进 [`.worktreeinclude`](working-with-agents.zh-CN.md#准备-worktree),这样每个 worktree 里都会有。setup 和校验用到的工具也要在那里装好。

### 在另一台机器上启动工作项

```bash
herdr-scrum item start S-12 --on mini   # 同时把它分配给 mini
herdr-scrum item start S-12 S-14        # 各自在所分配的机器上启动
```

在看板上,对分配给其他机器的工作项按 `s` 也一样,标记几项后同时启动也可以:对话框写明每一项在哪台机器上启动。要在[共享看板](#共享看板)的主机上这样做。两台电脑都需要后台定时任务,最好还有[实时连接](facilitator-and-notifications.zh-CN.md#实时连接):在两边各运行一次 `herdr-scrum watch install`。`--on` 后面写这台电脑的名称时,就在这里启动。

基础分支上另一台机器缺少的提交会一起送去,不需要你推送或拉取。这个工作项[已经做过的部分](#在另一台机器上接着做)也会一起送去。其他没有提交的改动,和只在其他分支上的提交,留在这里。

**Agent 开始工作之前。** 工作项留在 Ready,卡片上显示 `▣ mini · 启动中`,详情和 `item show` 说明已经过了多久。这期间不能再启动一次,手动也只能取消它或把它[收回](#收回工作项):`mini` 答复 Agent 已经启动时,它会自己进入 In Progress。两件事都记入历史。

**目前还不行的。** 另一台机器缺少的提交超过 64 MB 时不能这样送去:先更新那里的克隆,再在那里运行一次 `boards join`。

### 给其他机器的工作项排队

[启动队列](working-with-agents.zh-CN.md#排队启动)也接受由其他机器来做的工作项。所以你可以一次把活全部分好,每一项能在它的机器上启动时就会派过去:

```bash
herdr-scrum item start S-20 S-21 S-22 --queue             # 各去所分配的机器
herdr-scrum item start S-21 S-22 --on mini --queue        # 先分配给 mini
```

工作项依赖的各项全部 Done 并且[已经合并](working-with-agents.zh-CN.md#排队启动)、它的机器在线并且有空位时,就会派发。它从那一刻这里的基础分支所在的提交开始,所以不管所依赖的工作项是在哪台机器上做的,那里的 worktree 里都有它们合并后的改动。

- **空位**按[每台机器分别](sprints.zh-CN.md#容量与-wip-上限)计算。已经派发的工作项从那一刻起就占用那里的名额,不等 Agent 开始工作。一台机器满了或离线,只耽误它自己的工作项:其他机器和这台电脑的照常启动。
- **机器离线时**,工作项一直等着,几天也可以。这不算失败,也不会轮到你。机器恢复后会自动派发。
- **在等什么**,详情、`item show` 和对话框里都有写明:「排队等待在 mini 上启动 · 等 S-20」、「· 等它上线」、「· 等那里有空位,前面 2 项」或「· 有空位就轮到它」(命令行里是 `queued to start on mini · waits for S-20` 等)。卡片上地方小,显示「排队启动 · 等 S-20」、「等 mini 上线」、「排在 mini 上 · 前面 2 项」或「mini 有空位就启动」。
- **要取消**,在工作项上按 `s`,再按 `c` 和 `y`,或者运行 `item unqueue S-22`。在那里的 Agent 开始工作之前都可以,已经派发的也行:那台机器会停下已经开始的准备。工作项留在 Ready,分配不变。
- **没能在那里启动时**,不管是[下面](#没有启动时)的哪种原因,它都会离开队列,后面的一项补上。你撤销了它的机器、把那台机器设成[不分配](#哪些机器接新的工作项)、停止了共享,那台机器退出了看板,或者工作项[超过了它的难度上限](#哪些机器接新的工作项)时也一样,因为它不可能再派过去了。

你指定了机器的工作项,队列从不改到别的机器。不需要打开任何东西:后台定时任务每分钟派发一次到时候的工作项,[实时连接](facilitator-and-notifications.zh-CN.md#实时连接)几秒内就会派发。

### 由队列选机器

不必给每一项都分配机器。写明哪些机器优先,剩下的由队列分:

```toml
[machines.next-m6]
priority = 1

[machines.mini]
priority = 2

[wip_limits]
in_progress = 2
```

```bash
herdr-scrum item start S-20 S-21 S-22 --queue             # 没有分配机器的,由队列选
herdr-scrum item start S-20 S-21 --queue --anywhere       # 不管怎样设置,这几项都由队列选
```

看板是共享的,并且主机的 `config.toml` 里至少有一台机器写了 [`priority`](#哪些机器接新的工作项),或者这台电脑设了 `assign = false` 时,没有分配机器的工作项由队列选。这台电脑只设了 [`max_difficulty`](#哪些机器接新的工作项) 时,超过上限的由队列选,其余的照常在这里启动。在看板上按 `s` 也一样。没有这些设置时,用 `--anywhere` 要求由队列选;已经分配的会先取消分配。其他情况下,以及不加 `--queue` 时,没有分配机器的工作项都在这台电脑上启动。

- **选哪台。** 工作项依赖的各项全部 Done 以后,从已经加入看板、在线、有空位、没有[离开](#带走一台机器)、没有设 `assign = false`、并且接受这个[难度](#哪些机器接新的工作项)的机器里选。先看 `priority`;相同时选正在做的工作项最少的;还相同时先选这台电脑,再按名称。这台电脑总算在线,但它的 Herdr 会话都连不上时不选它。
- **没有合适的机器时**,工作项等着,哪台先上线或空出位置就去哪台。排在前面的先选。指定了机器的工作项只等它自己的机器,不耽误后面的。工作项超过了看板所有机器的难度上限时,离开队列,轮到你处理。
- **没有设置 `[wip_limits]` 时**,每台机器总有空位,所以只要最优先的机器里有一台在线,所有工作项都去那里。
- **在哪里看。** 卡片显示现在会选的机器:`▣ 由队列选 → next-m6`,没有合适的就只有`▣ 由队列选`。详情、`item show`、`s` 的对话框和 `--dry-run` 写明「由队列选,现在会选 next-m6」(命令行里是 `chosen by the queue, now next-m6`),以及在等什么,例如「等机器上线」。启动之前,这个结果还可能变。
- **选定以后**,工作项分配给那台机器,不再改变,历史里记下「由队列选定 next-m6」。选了这台电脑时,和平常一样在这里启动,仍然没有分配机器。
- **没能在那里启动时**,工作项离开队列,轮到你处理,不会换一台再试。派发之前那台机器刚好离线或满了,不算失败,队列会重新选。
- 改设置之前已经在队列里的,仍按当时的决定。要让队列为它选,先取消排队,再排一次。只有这台电脑的 `max_difficulty` 和工作项的难度马上生效:变得超过上限的改由队列选别的机器,不再超过的就在这里启动(没有别的理由要由队列选时)。停止共享以后,原来由队列选的都在这台电脑上启动。

### 工作项怎样在那里启动

- 它总有自己的 worktree,不管那里的 `workspace_mode` 是什么,并从主机指定的提交开始。那个克隆的 `main` 分支[比较旧](#每台机器上的基础分支)也没关系。Agent 最后合并的是 `hub/main`,也就是从主机来的内容。
- 几个工作项会同时启动,各有自己的标签页。其中一个 setup 很慢或者失败,不会耽误其他几个;那里的 WIP 上限也不会。
- 完成定义(DoD)、校验的时限、语言和 setup 命令都来自主机。只有 `[agent_args]`、自定义的任务简报和[最多同时校验几个工作项](review-and-merge.zh-CN.md#校验队列check-queue)用那台电脑自己的。
- 如果 setup 在那里要用别的命令,把它写进那台电脑的[配置](configuration.zh-CN.md),放在这块看板的名称下面。这时用它,不用主机的。那里为所有看板写的 setup 不起这个作用:

  ```toml
  [boards.demo.worktree]
  setup = "pnpm install --offline"
  ```

- Agent 用的命令和平时一样。`item show`、`item check`、`item block`、`item unblock` 和 `item move KEY review` 只要是从 Agent 的窗格或它的 worktree 里运行的,操作的就是那台电脑上的工作项。在那里的其他地方,看到的都是副本。

### 在另一台机器上接着做

工作项[已经做过一部分](working-with-agents.zh-CN.md#已有的进度)时,全部内容都会送去:分支上的提交,和没有提交的改动。那里的 Agent 看到同样的提交和同样的改动,改动仍然没有提交,任务简报要求它接着做。命令会说明这一点,历史里有对应的提交:

```console
$ herdr-scrum item start S-12 --on mini
dispatched S-12 to mini; it stays Ready until its agent has started there
agent:     claude
earlier:   S-12 goes on with the commits and the uncommitted changes on scrum/demo/s-12
...
```

- **主机上的 worktree 保持原样。** 里面的改动同时保存在 `refs/scrum/outgoing/s-12`,直到工作项合并。另一台机器做完送回来时,用送回来的内容替换这些改动。如果你在这期间又改了别的,[报告就要等待](#其他机器做完的工作项)。
- **那台机器上原有的内容不会丢。** 那里的分支或 worktree 有主机没有送去的内容时,先保存到一个引用里,例如 `refs/scrum/kept/s-12-0b0e5c1a`。那台电脑上的工作项历史和任务简报都会写明是哪个。它会一直保留,不需要时在那里用 `git update-ref -d` 加上它的名称删除。
- Git 忽略的文件不会送去。那里有这样的文件挡路时,不会覆盖它:工作项不启动,并告诉你是哪个文件。
- **那台机器要认识这个功能。** 那里的 herdr-scrum 是旧版本时,工作项不启动,并告诉你要更新它。没有人做过的工作项照常启动。

### 没有启动时

条件和在主机上启动时一样。另外,那台机器要在线,并且已经加入看板;否则什么都不会发出,命令当场说明。加了 [`--queue`](#给其他机器的工作项排队) 时,只要求它已经加入。发出以后遇到下面的情况,工作项留在 Ready、[轮到你](board.zh-CN.md#轮到你),并[通知你一次](facilitator-and-notifications.zh-CN.md#通知),写明原因:

- `mini` 两分钟内没有取走。这时会撤回,不会过了几小时又突然启动;
- `mini` 没能启动 Agent:Herdr 会话没有打开;setup 失败,并附上它最后的输出;或者启动被中断,例如电脑关机了。只启动到一半的 Agent 会在那里被关掉;
- `mini` 的 herdr-scrum 太旧,不认识送去的内容。请在那里更新;
- 同步服务拒绝接收,或者提交没能送出;
- `mini` 取走之前,同步服务上的提交已经不在了,它只保留一段时间。

两边都不会自动重试。解决原因以后再启动一次,或者用 `--on` 换一台机器。只有 `mini` 的克隆缺少工作所依赖的提交时,才会自动补发一次。

再次在那里启动同一个工作项时,以新的一次为准。那里先前的 Agent 会被关掉。下一个 Agent 接着[主机上已有的进度](#在另一台机器上接着做)做;主机上没有时,接着那里的 worktree 里已有的内容做。

### 没做完的也存在主机上

Agent 在另一台机器上工作时,主机每隔几分钟就会得到它的进度:提交、还没有提交的改动和新文件。那台机器中途离开时,可以[收回工作项](#收回工作项),从这里接着做。详情和 `item show` 写明进度存到了哪一刻:

```console
  progress:    saved as of 14:05, with what was not committed
```

在另一台机器的看板副本上,详情和 `item show` 不显示这一行:存下的进度只在主机上。

- 有变化时才发送,最多每两分钟一次。
- **Agent 不会察觉。** 它的分支、文件和暂存的内容都不变,也不会运行 Git 的 hook。
- **Git 忽略的文件从不发送。** 其他文件都会经过同步服务,它能看到内容。所以有密码的文件要写进 `.gitignore`。
- 主机只保留最新的一份,放在 `refs/scrum/saved/s-12`,和工作项的分支分开。审核和合并都不用它:[完工报告](review-and-merge.zh-CN.md#完工报告completion-report)自己带有全部内容。收到报告以后,以及工作项 Done 或取消以后,它会被删除。
- **一次最多发送 16 MB。** 超过时不发还没有提交的改动,详情会说明它们只在那台机器上。只算提交也超过时,主机保留已有的那一份。那台机器上的 `hub status` 会说明原因。
- 主机的 herdr-scrum 太旧、还不支持时,不会存下进度,其他一切照常。

## 其他机器做完的工作项

其他机器上的 Agent 和这里的一样,用[完工报告](review-and-merge.zh-CN.md#完工报告completion-report)交付:

```bash
herdr-scrum --board my-repo item move S-12 review --summary "加了重试;测试通过"
```

和在任何 worktree 里一样,改动要先全部提交。总结、提交、校验结果和[遗留事项](review-and-merge.zh-CN.md#遗留事项follow-up)随后在同一条[消息](#机器之间的消息)里交给主机。这时 Agent 就可以结束了,连不上同步服务时也一样。

在主机上,Herdr 的一个标签页把提交放到工作项的分支上,并像启动新 Agent 时那样[准备好](working-with-agents.zh-CN.md#准备-worktree)它的 worktree。然后工作项进入 Review,之后的一切都和 Agent 在这里做的一样。

- 几份报告互不等待。合并仍然[一次一项](review-and-merge.zh-CN.md#一次只合并一项)。
- 即使看板的 `workspace_mode` 是 `shared` 或 `per-item`,这样的工作项也有自己的 worktree,也会合并。
- 在那台机器上已经通过的校验,[在这里同样算数](review-and-merge.zh-CN.md#其他机器上的校验)。

**需要等待时。** 例如主机上没有运行 Herdr,或者那里的 worktree 有未提交的改动,工作项就保持原样。详情和 `item show` 会说明原因,并[通知你一次](facilitator-and-notifications.zh-CN.md#通知)。主机会自己再试,至少每一两分钟一次。想马上再试,就运行:

```bash
herdr-scrum item take-in S-12
```

**worktree 准备不了时**,工作项已在 Review,但不会继续:卡片显示「⚠ 需要你处理」,详情里有输出的结尾。排除原因以后,运行同一条命令。

**来得太晚时**,也就是你已经[收回了工作项](#收回工作项),或者重新派了出去,报告不会改变任何东西。它记在工作项的历史里,并写明提交保存在哪里,例如 `refs/scrum/incoming/s-12-0b0e5c1a`。在 `git log` 和 `git merge` 里,它可以像分支名一样使用。

### 退回返工

Review 里的工作项会回到原来那台机器,不管是谁[退回](review-and-merge.zh-CN.md#返工rework)的:你用 `item rework` 或 `w`、[自动审核](review-and-merge.zh-CN.md#自动审核automatic-review),还是[合并失败](review-and-merge.zh-CN.md#unmerged)。

```console
$ herdr-scrum item rework S-12 "重试没有测试。"
S-12 is In Progress again; mini gets the reason and goes on with it
```

- 命令不等那台机器。它离线时命令会说明,等它恢复以后再收到原因。
- 那里的 Agent 还在运行时,直接把原因发给它。已经退出时,在同一个 worktree 里启动同一种新的 Agent,任务简报附上历次退回原因。`--agent` 和 `--agent-arg` 不起作用。
- 分支上只有主机才有的提交会一起送去,例如你把基础分支合并了进去。那里的分支先移到这些提交,Agent 再继续。如果这样会丢掉 Agent 没有提交或没有报告的内容,分支就不动,而是让 Agent 自己从 `refs/scrum/incoming/s-12` 合并。
- [合并失败](review-and-merge.zh-CN.md#unmerged)以后,Agent 要先合并[基础分支](#每台机器上的基础分支)的最新提交,所以这些提交到了那里,它才会收到原因。通常只要几秒。
- 你已经让那台机器[离开](#带走一台机器)时,由另一台机器返工:工作项回到 Ready,排在启动队列最前面,下一个 Agent 会收到原因。
- 下一份报告和第一份一样接收。Agent 改写了自己的提交时,主机上的分支会跟上。主机的 worktree 有未提交的改动时,报告和上面说的一样先等待,改动不会丢。

**那里没有人继续时**,工作项回到 Review,[轮到你](board.zh-CN.md#轮到你),并[通知你一次](facilitator-and-notifications.zh-CN.md#通知),写明原因:例如 Agent 处于 Waiting for Approval、setup 失败、电脑中途关机,或者同步服务上的提交已经不在。解决以后再退回一次。只有那台机器缺少返工需要的提交时,才会自动补发一次。补发以后仍然不够,或者没法补发时,同样轮到你:Agent 不会过后自己开始。

### 给那里的 Agent 发消息

不管 Agent 在哪台机器上工作,主机上的 `item prompt` 和 `p` 都能给它发消息:

```console
$ herdr-scrum item prompt S-12 "先提交再继续"
sent to mini, where the agent of S-12 works
```

- 消息在主机上记下以后,命令马上结束。对方离线时会说明离线了多久,等它恢复以后再送到:`sent to mini, which has been offline for 3h 20m; the agent of S-12 gets it once that machine is back`。这台电脑自己连不上同步服务时,消息先留在这里。
- 几条消息按你发出的顺序送到,每条只送一次。
- 那里的 Agent 还没有启动,或者这次派发已经结束时,会被拒绝。

Agent 正在等待审批、已经退出,或者那里没有打开的 Herdr 会话时,消息无法交给它。那台机器会报告原因,不会自动重试。工作项历史里有原因和消息的开头;开启了[通知](facilitator-and-notifications.zh-CN.md#通知)时,你也会收到通知:

```text
S-12: not delivered by mini, the agent is Waiting for Approval: 先提交再继续
```

看板开着时也会提示;在这个工作项上按 `p` 可以取回原文,再发一次。`maybe not delivered` 表示那台机器送到一半时被中断,Agent 可能已经收到,重发之前先到那里看一下。

### 查看那里的工作

- **Agent。** `item focus` 和 `f` 会[请那台机器在 Herdr 里跳到它](#跳到另一台机器上的-agent)。
- **改动。** 提交随[完工报告](review-and-merge.zh-CN.md#完工报告completion-report)一起回到主机。从那时起,`D` 和平时一样[显示它们](review-and-merge.zh-CN.md#查看改动)。在那之前,它会说明代码在哪台机器上。[主机上存下的进度](#没做完的也存在主机上)可以用 Git 查看,例如 `git diff main...refs/scrum/saved/s-12`。

### 跳到另一台机器上的 Agent

在看板上按 `f`,或运行 `item focus`,也能到另一台机器上的 Agent。这台电脑请那台机器帮忙,那里的 Herdr 把焦点移到这个 Agent。然后你只要在 Herdr 的侧边栏选择那台机器:

```text
$ herdr-scrum item focus S-12
asking mini to show the agent of S-12…
mini shows the agent of S-12 now; select that machine in the sidebar of Herdr
```

- **从哪里都可以。** 在主机上能到其他机器上的 Agent;在[已加入的看板](#在另一台机器上打开看板)上,能到主机和第三台机器上的 Agent。审核或合并进行中时,到的是那个 Agent,和在主机上一样。
- **名称**是 `hub status` 里的机器名。侧边栏里显示的是你在 Herdr 里给它起的名称,可能不同。
- **只移动焦点。** Agent 不会收到任何输入,工作项和它的历史也不变。
- **一般要几秒钟**,看板在这期间照常使用。被请求的机器要有[实时连接](facilitator-and-notifications.zh-CN.md#实时连接)。没有时,它每分钟才取一次消息,多半赶不上。
- **不会过后才跳。** 那台机器有 30 秒的时间。过了以后请求就不起作用,所以你在那里做别的事时,焦点不会突然移动。

没有跳时,提示会说明 Agent 在哪台机器上,以及原因:

- 那台机器离线,或者那里没有打开的 Herdr 会话。
- Agent 已经退出,或者还没有启动。
- 那里的 herdr-scrum 太旧。请更新它;在那之前,到那里运行提示里的命令,例如 `herdr agent focus scrum-demo-s-12`。
- 在已加入的看板上,给第三台机器的请求由主机转告,所以主机也要在线,版本也要够新。
- 没有收到回答(`no answer came`),说明那台机器已经收到请求,焦点可能已经移动。请到那里看一下。

### 工作项完成以后

工作项在主机上 Done 或取消以后,另一台机器得知后会自己清理:结束 Agent、移除 worktree、删除分支。

主机没有的内容会留在那里:有未提交改动的 worktree,以及有提交没有报告过的分支。那台电脑上的工作项历史会写明留下了什么和原因;那里开启了[通知](facilitator-and-notifications.zh-CN.md#通知)时,你也会收到通知。

## 收回工作项

另一台机器正在做的工作项随时可以收回,那台机器离线时也可以:

```bash
herdr-scrum item take-back S-12
```

在看板上,选中这个工作项并按 `M`。看板会先说明那台机器是否在线、那里的 Agent 是否在工作、[主机上存下的进度](#没做完的也存在主机上)到了哪一刻,以及其余的留在哪里。

- **工作项立刻回到 Ready**,并取消分配,之后可以在这台电脑或别的机器上启动。在 Review 里的工作项也一样;如果结果没有问题,请改为接受它。正在审核或合并时,要先取消那一步。
- **另一台机器得知后停下 Agent。** 有[实时连接](facilitator-and-notifications.zh-CN.md#实时连接)时只要几秒,没有它时需要一两分钟;机器离线时,等它恢复后再停。在那之前,Agent 的报告不起作用。
- **主机上存下的提交会放到工作项的分支上**,例如 `scrum/demo/s-12`。当时没有提交的改动留在 `refs/scrum/saved/s-12`,就在这个分支的后面。主机上的分支有不属于那份工作的提交时,分支保持不变,工作项的历史会写明那份工作在哪里。
- **在线的机器会把其余的送来**:Agent 一停下就发送,包括没有提交的改动,到了以后同样处理。没有什么会等它,[让机器离开](#带走一台机器)时除外。它到达之前你已经启动了工作项,它就不再起作用。离线的机器以后也不会再被要求发送。
- **下一个 Agent 会[接着这些内容做](working-with-agents.zh-CN.md#已有的进度)**,在这台电脑或[任何一台机器](#在另一台机器上接着做)上都可以。没有存下过进度、也没有收到过报告时,按看板的设置启动。
- **那台机器上也全部保留**:分支、worktree 和里面还没有提交的改动。命令和看板都会写明是哪个分支。再在那台机器上启动它时,如果那里的内容比主机上的多,多出来的部分会另外保存。
- [关闭或取消冲刺](sprints.zh-CN.md#时间盒范围与流动)时,没有完成的工作项也会收回。手动把工作项移到 Ready 或 Backlog 不会收回它,会被拒绝。

**结束连接之前。** 还有工作项在另一台机器上时,主机上的 `boards unshare`、`hub revoke` 和 `hub disconnect` 会被拒绝,否则这些工作项会一直等一份不会来的报告。那台机器上的 `boards leave` 和 `hub disconnect` 也一样。命令会列出这些工作项,以及要运行什么。`hub revoke` 只看要移除的那台机器上的工作项。

主机或同步服务永远不会恢复时,没有人能收回工作项。这时在另一台机器上运行 `herdr-scrum hub disconnect --force`:它停下这些工作项的 Agent,保留它们的分支。

## 带走一台机器

要带一台电脑出门,或者要用它做别的事时,在主机上说一声:

```bash
herdr-scrum hub away macbook-pro
```

命令先列出哪些工作项会转给其他机器,以及每一项在主机上存下了多少,然后请你确认。不在终端里运行时需要加 `--yes`。

- **那里正在做的(In Progress)、阻塞的(Blocked)和即将启动的**会被[收回](#收回工作项),排到启动队列的最前面,由队列[选机器](#由队列选机器),和你的设置无关。那里的 Agent 会停下。下一个 Agent 种类不变,从[存下的进度](#没做完的也存在主机上)接着做,包括没有提交的改动。那台机器在线时,工作项先等它最后一份进度,最多两分钟。什么都没有存下时,从头做。
- **在 Review 里的**不动,它的提交已经在主机上。机器离开期间,它如果被退回返工,就由另一台机器来做,并带上退回的原因。
- **你指定给它、还在启动队列里的**等它回来。命令会列出这些工作项;不想等的话,把它们分配给别的机器。
- **没有别的机器接受的**留在那里做完,返工也回到那里:它比其他机器的[难度上限](#哪些机器接新的工作项)都难,或者根本没有别的机器。命令会列出是哪几项、为什么。以后有机器接受它了,例如你调高了那台的 `max_difficulty`,就转过去接着做。
- **不再得到新的工作项。** 队列会跳过它,你也不能把工作项分配给它。

`hub away macbook-pro --keep` 只做最后这一条:它手上的在那里做完,退回返工时也回到那里。

它回来以后:

```bash
herdr-scrum hub back macbook-pro
```

已经转交的留在现在的机器上。在看板上,这两件事都是在按 `M` 出现的列表里选中那台机器,再按 `Ctrl-O`。对正在另一台机器上的工作项按 `M` 时,在出现的问题里也可以按 `Ctrl-O`。这个列表、`hub status` 和它的 `--json` 都写明机器从什么时候起离开。

每个工作项的历史会写明从哪台机器转到哪台,接着哪一刻的进度。设了 `[notifications] enabled` 时会通知你一次。没有提交的改动太大、没有传过来时,两处都会说明它们只在原来那台机器上。无论怎样,原来的机器都保留自己的 worktree 和分支,它的 Agent 之后的报告不起作用。

### 在要带走的机器上说

也可以就在要带走的那台电脑上说,不写名称:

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

它会告诉这台电脑加入的每块看板的主机,主机做的和上面完全一样。所有没做完的工作项都已收回、最后一份进度也到了同步服务以后,命令才说可以断开。

- **最多等两分钟**;主机离线时不等。刚断线的主机在最多两分半内仍算在线,所以命令会等它,然后写明从什么时候起没有它的消息。无论怎样,都会先把最新的进度送到同步服务。然后命令逐项列出没有转交的工作项、原因、进度存到了哪一刻,以及现在断开意味着什么。这时命令以错误结束,可以再运行一次。
- **离线的主机**一恢复联网就转交,从存下的进度接着做;那时这台电脑可以已经断开。
- **没有别的机器接受的**算作没有转交。主机不会说明为什么把工作项留在这里,所以命令会等满两分钟。在主机上运行 `hub away macbook-pro` 可以看到原因。
- **主机的版本较旧时**,它不认识这条消息,什么也不转交。命令会说明;请先更新主机上的 herdr-scrum。
- `--keep` 和 `--yes` 与在主机上时相同。

不写名称的 `herdr-scrum hub back` 说明这台电脑回来了。在那之前它不再得到新的工作项,在它上面运行 `hub status` 会写明从什么时候起。

只是主机的电脑上,这两条命令都会被拒绝,什么也不改:它的看板只能在它上面改动,它离开期间一切都会停下。

### 机器离线太久时

默认情况下,离线的机器上的工作项[一直等它](#机器离线时)。随时可能合上的笔记本电脑,可以设定离线多少分钟以后由其他机器接着做:

```toml
[machines.macbook-pro]
hand_over_after_mins = 20
```

- 只转交由队列选定那台机器的工作项。你自己分配给它的留在那里,通知里会列出来;`hub away` 会把这些也转交。
- 合上盖子的笔记本电脑隔一阵醒来几十秒,不算回来。它要连续在线满五分钟才算;在那之前时间继续计算,队列也不选它;`hub status` 和按 `M` 出现的列表会写明它从什么时候起恢复联网(`back since`),以及队列还不选它。
- 同步服务或这台电脑停过以后,所有机器看起来都离线了很久。所以要等这台电脑自己看到那台机器离线满两分钟,才会转交。
- 没有别的机器接受的工作项留在原处,例如对它们来说太难。通知里也会列出来。
- 用 `--keep` 离开的机器保留它的工作项。

## 移除机器

先[收回](#收回工作项)在那台机器上的工作项。

在第一台机器上运行 `hub revoke`,同步服务就不再接受另一台机器的任何请求:

```bash
herdr-scrum hub revoke mini
```

在任何一台机器上,`hub disconnect` 会删除它自己的令牌和密钥,并移除实时连接;后台定时任务保留。这里不再显示其他机器的看板。它不会通知同步服务,所以那里仍然列着这台机器,直到你撤销它:

```bash
herdr-scrum hub disconnect
```

## 令牌和密钥

两者只保存在状态目录的 `hub.json` 里,就在数据库旁边,只有你的用户能读。数据库、备份、日志和任何输出里都没有它们。看板的备份里也没有连接信息。

同步服务要有 `https` 地址,证书要能被浏览器接受。只有服务就在同一台电脑上时才能用 `http`,否则令牌会不加密地经过网络。

## 使用代理时

在终端里,herdr-scrum 使用你的 shell 在 `ALL_PROXY`、`HTTPS_PROXY` 或 `HTTP_PROXY` 里写明的代理,SOCKS 代理也可以。`NO_PROXY` 列出的地址直接连接。同步服务在你自己的网络里时,例如 Tailscale,代理可能连不到它。这时把它加进去:

```bash
export NO_PROXY="$NO_PROXY,.ts.net"
```

后台定时任务和实时连接总是直接连接,因为它们由 launchd 或 systemd 启动,没有你 shell 里的变量。

## 出问题时

`herdr-scrum doctor` 和 `herdr-scrum hub status` 会询问同步服务,并说明哪里不对:

| 提示 | 怎么办 |
|---|---|
| 连不上同步服务,或者它没有及时回答 | 检查网络,以及同步服务是否在运行。你的 shell 使用[代理](#使用代理时)时,检查代理是否在运行、能不能连到同步服务。这台电脑会自己再试,至少每分钟一次。 |
| 同步服务的证书无效 | 更新证书,或校准这台电脑的时钟。 |
| 同步服务不再接受这台电脑 | 它已被撤销。取得新的连接码,重新运行 `hub connect`。 |
| herdr-scrum 或同步服务版本太旧 | 更新提示里说的那一个,再运行 `hub status`。 |
| 时钟和同步服务相差超过 5 分钟 | 让两台电脑都自动校准时间。 |
| 一条消息的签名不是用你这些机器的密钥做的 | 如果提示里的机器是由以前的第一台机器邀请的,先撤销它,再重新邀请。如果不是,就是有人在同步服务上改过这条消息:查一下谁能接触到它。 |
| 一台机器看不懂某条消息 | 在两台电脑上都更新 herdr-scrum。 |
| 同步服务拒绝了一条消息,或者消息附带的文件损坏、丢失 | 更新同步服务和 herdr-scrum。提示里写着这条消息关于哪个工作项。 |
| 没做完的工作没有发送,或者没有存下(`unfinished work not sent`、`not saved`) | 提示里写明了原因。如果是因为一个不属于仓库的大文件,把它写进 `.gitignore`。 |
| 实时连接没有运行 | 运行 `herdr-scrum watch install`。在这之前,变化每分钟到达一次。 |
| 副本的签名不对 | 和上面消息的签名不对时一样。 |
| 同步服务不再向这台电脑提供某块看板 | 它不再共享了,或者重新共享过。再运行一次 `boards join`,或者运行 `boards leave`。 |

- 同步服务不响应时,不会耽误看板:后台定时任务先同步看板,再给同步服务 5 秒。[消息](#机器之间的消息)附带的文件再多给大约 20 秒,[共享看板](#共享看板)的副本在两个方向上各自最多一分钟,没有传完的一分钟后继续。如果实时连接这时正在和同步服务通信,定时任务就先等它,最多等 10 秒。
- 机器被撤销或版本太旧时,只有你能解决,这台电脑就不再询问,并[通知你一次](facilitator-and-notifications.zh-CN.md#通知)。`hub connect`、`hub status` 或更新解决了问题以后,它会继续。
