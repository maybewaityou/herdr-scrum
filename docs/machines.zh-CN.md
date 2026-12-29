# 多台机器

[← README](../README.zh-CN.md) · [English](machines.md) | **简体中文**

你可以通过一个自己运行的小服务,把几台电脑连在一起。它叫同步服务,是单独的项目 `herdr-scrum-hub`,怎样运行见它的 README。

目前它的作用是:显示哪些机器在线,并保证工作项只会[分配](commands.zh-CN.md#机器)给真实存在的机器。你也可以[共享看板](#共享看板),但其他机器还不能打开它。没有共享的看板不会离开它所在的电脑。不用同步服务时,一切和以前一样,herdr-scrum 也不发送任何请求。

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

## 连接第一台机器

1. 在同步服务的网页上登记第一台机器,得到一串连接码,以 `hsc1.` 开头。
2. 在这台电脑上运行下面的命令,粘贴连接码:

   ```bash
   herdr-scrum hub connect -
   ```

3. 再运行下面的命令。以前装过后台定时任务,也要再运行一次:

   ```bash
   herdr-scrum watch install
   ```

   [后台定时任务](facilitator-and-notifications.zh-CN.md#后台定时任务)每分钟告诉同步服务这台电脑还在;没有它,其他机器会看到这台电脑离线。连接了同步服务以后,这条命令还会装上[实时连接](facilitator-and-notifications.zh-CN.md#实时连接),其他机器的变化几秒内就会到达这里。

也可以用 `hub connect CODE`,但连接码会留在 shell 历史里。写 `-` 时从标准输入读,也可以来自管道,例如 `pbpaste |`。

第一台机器会生成一把密钥,以后机器之间互相发送的内容都用它签名。只有这台机器能添加和移除其他机器。如果它丢了,在网页上重新登记一台第一台机器,同步服务就不再接受原来那台。新的那台密钥不同,所以要对其他每台机器重新运行 `hub revoke` 和 `hub invite`。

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
    mac   macos-aarch64  0.4.0  this computer
    mini  macos-aarch64  0.4.0  offline 12m
    vps   -              -      not connected yet
```

- 同步服务两分半钟没有收到一台机器的消息,就认为它离线。它上面的 Agent 可能还在工作。
- `hub status` 当场询问同步服务。看板显示的是这台电脑最近一次得到的结果:有实时连接时最多晚几秒,只有后台定时任务时最多晚一分钟。超过两分半钟没有新结果时,显示`未知`。
- `live connection` 一行说明这台电脑从什么时候起连着(`on`)或断开(`down`),或者没有程序在保持连接(`off`)。它下面一行是最近一次出的问题,这个问题可能已经过去。
- `messages` 一行说明这台电脑的[消息](#机器之间的消息)是否都已交给同步服务。
- `--json` 给程序提供同样的内容。两种输出都不包含令牌和密钥。

## 分配工作项

这台电脑连接以后,无论用 CLI、看板还是计划,工作项都只能分配给同步服务上登记过的机器。

- 在看板上按 `M`,会列出你的所有机器,并说明哪些在线。
- 分配给这台电脑的工作项可以在这里启动,和没有分配时一样。
- 以前分配给其他名称的工作项保持不变,在卡片、详情、`item show` 和 `item list` 里会注明没有登记(`not registered`)。你撤销一台机器以后,它的工作项也是这样。

### 机器离线时

一台机器离线时,正在它上面进行(In Progress)或阻塞(Blocked)的工作项,卡片上会显示离线了多久:`▣ mini · 离线 5分钟`。超过 30 分钟后,状态行也会列出这台机器和这些工作项,例如 `mini 离线 42分钟：S-12, S-14`,开启了 [Facilitator](facilitator-and-notifications.zh-CN.md#facilitator推动者) 时,它还会提醒你一次。机器恢复后几秒内,这些显示就会消失。

- 其他都不变:工作项的状态和分配保持原样,照常计入那台机器的[上限](sprints.zh-CN.md#容量与-wip-上限),也不会因此轮到你。
- 这台电脑自己连不上同步服务时,不知道哪些机器离线。两分半钟以后,它不再显示离线,也不提醒。

## 共享看板

```bash
herdr-scrum boards share          # 当前仓库的看板,也可以写明:share demo
herdr-scrum boards unshare
```

在哪台电脑上共享,哪台就是这块看板的主机:看板留在那里,也只能在那里修改,其他机器看到的是副本。`boards`、[标题栏](board.zh-CN.md#标题栏)和[所有看板](board.zh-CN.md#所有看板)的列表会标明哪些看板已共享。

- 同步服务会得到看板的名称和仓库的第一个提交,其他机器以后靠这个提交找到自己的那份克隆。所以看板要有仓库,仓库里要有提交,浅克隆也不行。
- 同名的看板只能由你的一台机器共享。
- 用 `boards rename` 改名以后,再运行一次 `boards share`,同步服务才会得到新名称。

**副本里有什么。** 这块看板的全部内容:工作项的文字和历史、评论、报告、审核、冲刺,以及仓库和 worktree 的路径。里面没有你的其他看板,没有仓库里的文件,也没有审核和合并时 Agent 用来提交结果的令牌。副本带有签名,被人改过时其他机器会发现;但它没有加密,运行同步服务的人能看到内容。

**什么时候发送。** 只有其他机器正开着这块看板,而且看板在上一份副本之后有变化时才发送。有[实时连接](facilitator-and-notifications.zh-CN.md#实时连接)时,改动几秒内就会发出,两份副本至少相隔两秒;没有它时,由后台定时任务每分钟发送一次。看板和命令从不等它们。

**没有送到时。** 标题栏显示`已共享，副本没有送到`,`hub status` 说明原因:

```console
  shared boards:
    demo  last copy 12m ago
          WARNING 40s ago: the hub did not answer in time; check the network and whether the hub runs
```

这台电脑会自己再试,而且只发送副本里还缺的部分。

**不想再共享时。** `boards unshare` 让同步服务删除它的副本。同步服务没有回答时,看板仍是共享的,命令会说明。[删除看板](commands.zh-CN.md#删除看板)之前要先这样做,否则会被拒绝;运行 `hub disconnect` 之前也要先这样做,因为它只在这台电脑上结束共享,同步服务会一直保留副本,直到你撤销这台机器。

## 机器之间的消息

关于共享看板,一台机器要告诉另一台的事,都作为消息经过同步服务。这些都自动进行,没有命令会等它。

- **不会丢。** 消息先存在数据库里,直到同步服务收下;同步服务再保存到另一台机器收下为止,最多 30 天。其中一方没有运行时,消息会等着,以后按原来的次序送到。
- **不会重复生效**,即使电脑在处理到一半时关机。
- **优先发送。** 有[实时连接](facilitator-and-notifications.zh-CN.md#实时连接)时几秒内送到,正在发送很大的看板副本时也一样;没有它时,需要一两分钟。暂时处理不了的消息,只会让同一个工作项后面的消息等待。
- **都有签名。** 途中被改过的或伪造的消息会被丢弃,并[通知你一次](facilitator-and-notifications.zh-CN.md#通知)。

`hub status` 显示还有几条没有交给同步服务,以及收发消息时最近一次出的问题。这个问题可能已经过去:

```console
  messages: 3 not sent yet, the oldest for 5m
    last problem, 40s ago: the message `has` is not sent yet: the hub did not answer in time; check the network and whether the hub runs
```

## 移除机器

在第一台机器上运行 `hub revoke`,同步服务就不再接受另一台机器的任何请求:

```bash
herdr-scrum hub revoke mini
```

在任何一台机器上,`hub disconnect` 会删除它自己的令牌和密钥,并移除实时连接;后台定时任务保留。它不会通知同步服务,所以那里仍然列着这台机器,直到你撤销它:

```bash
herdr-scrum hub disconnect
```

## 令牌和密钥

两者只保存在状态目录的 `hub.json` 里,就在数据库旁边,只有你的用户能读。数据库、备份、日志和任何输出里都没有它们。看板的备份里也没有连接信息。

同步服务要有 `https` 地址,证书要能被浏览器接受。只有服务就在同一台电脑上时才能用 `http`,否则令牌会不加密地经过网络。

## 出问题时

`herdr-scrum doctor` 和 `herdr-scrum hub status` 会询问同步服务,并说明哪里不对:

| 提示 | 怎么办 |
|---|---|
| 连不上同步服务,或者它没有及时回答 | 检查网络,以及同步服务是否在运行。这台电脑会自己再试,至少每分钟一次。 |
| 同步服务的证书无效 | 更新证书,或校准这台电脑的时钟。 |
| 同步服务不再接受这台电脑 | 它已被撤销。取得新的连接码,重新运行 `hub connect`。 |
| herdr-scrum 或同步服务版本太旧 | 更新提示里说的那一个,再运行 `hub status`。 |
| 时钟和同步服务相差超过 5 分钟 | 让两台电脑都自动校准时间。 |
| 一条消息的签名不是用你这些机器的密钥做的 | 如果提示里的机器是由以前的第一台机器邀请的,先撤销它,再重新邀请。如果不是,就是有人在同步服务上改过这条消息:查一下谁能接触到它。 |
| 一台机器看不懂某条消息 | 在两台电脑上都更新 herdr-scrum。 |
| 同步服务拒绝了一条消息,或者消息附带的文件损坏、丢失 | 更新同步服务和 herdr-scrum。提示里写着这条消息关于哪个工作项。 |
| 实时连接没有运行 | 运行 `herdr-scrum watch install`。在这之前,变化每分钟到达一次。 |

- 同步服务不响应时,不会耽误看板:后台定时任务先同步看板,再给同步服务 5 秒。[消息](#机器之间的消息)附带的文件和[共享看板](#共享看板)的副本,各自再多给大约 20 秒,没有传完的一分钟后继续。如果实时连接这时正在和同步服务通信,定时任务就先等它,最多等 10 秒。
- 机器被撤销或版本太旧时,只有你能解决,这台电脑就不再询问,并[通知你一次](facilitator-and-notifications.zh-CN.md#通知)。`hub connect`、`hub status` 或更新解决了问题以后,它会继续。
