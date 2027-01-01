# 配置

[← README](../README.zh-CN.md) · [English](configuration.md) | **简体中文**

## 配置文件

设置写在 `~/.config/herdr/plugins/config/maybewaityou.scrum/config.toml` 里;设置了 `HERDR_PLUGIN_CONFIG_DIR` 时,在它指定的目录里。`herdr-scrum doctor` 会打印这个目录。没有写的设置使用默认值。

在看板上按 `,`,会用[你的编辑器](board.zh-CN.md#使用编辑器)打开这个文件,关闭编辑器后改动马上生效。文件还不存在时,打开的是一份模板,最常用的设置都写在里面并且注释掉了;有改动才会留下这个文件。在[其他机器的看板](machines.zh-CN.md#在另一台机器上打开看板)上按 `,`,打开的也是你面前这台电脑的配置文件。

- 只要有一个名称不认识或有别的错误,整个文件就无效。命令会给出警告,你自己运行的命令仍使用内置默认值。自动运行的步骤会暂停和设置有关的部分:从启动队列派发工作项和选机器、在本机启动排队的工作项、上报基础分支、自动审核、合并队列、完成定义的校验和提前准备。配置文件刚变得不可读时已经打开的标签页,以及正要开始的返工,也不会用默认值继续:它会说明原因,交回自己的名额,留给下一次同步继续。下一次同步会关掉那个标签页。消息照常收发,已到达的完工报告照常接入,电脑也保持在线;配置改好后,下一次同步自动继续。已经打开的看板保留原来的设置,并在各列上方说明错在哪一行、派发已暂停,直到改好为止。`doctor` 也会说明错在哪里。
- `[keys]` 里写错名称或值时,只是这一项[不生效](#按键):看板和 `doctor` 会给出警告,文件里的其余设置照常生效。
- `[小节]` 下面的内容,直到下一个小节为止,都属于这个小节。所以 `workspace_mode` 这类不属于任何小节的设置,要写在第一个 `[...]` 之前。如果在文件开头插入了一个小节,后面的设置位置就不对了,提示会说明其中一个设置现在在哪个小节里、应该移到哪里。
- 命令每次运行都会读取配置文件。`[ui]` 里的 `theme`、`locale`、`mouse`、`refresh_secs`、`columns` 和 `details` 只在打开看板时读取,其余设置在每次刷新时重新读取。按 `,` 改了这几项时,看板会说明要重新打开才生效。

## 全部设置

| 设置 | 用途 | 详见 |
|---|---|---|
| `default_board` | 命令不带 `--board` 时使用的看板 | [选择看板](commands.zh-CN.md#选择看板) |
| `default_sprint_days` | 新冲刺的长度,1 到 31 天(默认 14) | |
| `default_agent_kind`、`[agent_args]` | 启动哪种 Agent,带什么参数 | [Agent 类型与参数](working-with-agents.zh-CN.md#agent-类型与参数) |
| `[extra_agent_args.<类型>]` `easy`、`medium`、`hard`、`review`、`finalize` | 按工作项的难度,以及给审核者和收尾 Agent 再加的参数(默认没有) | [Agent 类型与参数](working-with-agents.zh-CN.md#extra-agent-args) |
| `workspace_mode` | Agent 在哪里工作:`shared`、`per-item` 或 `worktree` | [工作区模式](working-with-agents.zh-CN.md#工作区模式) |
| `agent_language` | 任务简报和 Agent 回复的语言 | [语言](working-with-agents.zh-CN.md#语言) |
| `[start]` `prompt_template`、`prompt_template_file` | 自己的任务简报模板 | [任务简报](working-with-agents.zh-CN.md#任务简报) |
| `[worktree]` `base_branch` | 工作项从哪个分支开始、合并回哪里 | [基础分支](working-with-agents.zh-CN.md#基础分支) |
| `[worktree]` `setup`、`setup_timeout_secs` | 怎样准备 worktree | [准备 worktree](working-with-agents.zh-CN.md#准备-worktree) |
| `[review]` `agent` | 默认的审核者 | [Agent 审核](review-and-merge.zh-CN.md#agent-审核) |
| `[review]` `fallback_agent` | Codex 额度不够时由谁审核 | [Codex 额度不够时](review-and-merge.zh-CN.md#fallback) |
| `[review]` `auto`、`max_rework` | 自动校验、审核和返工 | [自动审核](review-and-merge.zh-CN.md#自动审核automatic-review) |
| `[review]` `auto_done` | 自动接受 | [自动接受](review-and-merge.zh-CN.md#自动接受automatic-acceptance) |
| `[finalize]` `agent`、`merge_args` | 接受之后的测试、合并和清理 | [接受与合并](review-and-merge.zh-CN.md#接受与合并) |
| `[finalize]` `prepare_ahead` | 一项合并时要不要提前准备下一项(默认 `false`) | [提前准备下一项](review-and-merge.zh-CN.md#提前准备下一项) |
| `[agent_tests]` `max_mins` | Agent 用 `item test`、`item review test` 或 `item finalize test` 在后台运行命令时,看板最多等多久,1 到 1440 分钟(默认 60);按运行命令的那台机器自己的设置算 | [Agent 在后台等的命令](working-with-agents.zh-CN.md#item-test) |
| `[dod]` `items`、`enforce`、`timeout_secs` | 每个 Done 工作项必须满足什么 | [完成定义](review-and-merge.zh-CN.md#完成定义definition-of-done) |
| `[dod]` `max_running` | 这台电脑最多同时校验几个工作项,所有看板合在一起算(默认不限制) | [校验队列](review-and-merge.zh-CN.md#校验队列check-queue) |
| `[dor]` `require_acceptance`、`require_points`、`require_description`、`require_dependencies_done`、`max_points`、`enforce` | 每个 Ready 工作项必须具备什么 | [就绪定义](sprints.zh-CN.md#就绪定义definition-of-ready与-backlog-细化) |
| `[sprint]` `auto_close`、`forecast_sprints` | 冲刺怎样结束,以及预测 | [时间盒、范围与流动](sprints.zh-CN.md#时间盒范围与流动) |
| `[sprint_planner]` `skills` | 规划器采用的工作流 | [需求工作流技能](sprints.zh-CN.md#需求工作流技能) |
| `[sprint_planner]` `backend`、`command`、`args`、`timeout_secs` | 规划器运行什么命令 | [规划后端](sprints.zh-CN.md#规划后端) |
| `[sprint_review]` `tag`、`tag_prefix` | 关闭冲刺时打 Git tag | [Sprint Review](sprints.zh-CN.md#sprint-review) |
| `[wip_limits]` `in_progress`、`review`、`machines` | 移动、启动或解除阻塞时在途工作超过多少会警告,以及排队的工作项何时[启动](working-with-agents.zh-CN.md#排队启动) | [容量与 WIP 上限](sprints.zh-CN.md#容量与-wip-上限) |
| `[machines.<name>]` `priority`、`assign`、`max_difficulty` | 哪些机器接新的工作项,哪台优先,最难接受哪一档 | [哪些机器接新的工作项](machines.zh-CN.md#哪些机器接新的工作项) |
| `[machines.<name>]` `hand_over_after_mins` | 一台机器离线多少分钟以后,由其他机器接着做它的工作项;不写就从不转交 | [机器离线太久时](machines.zh-CN.md#机器离线太久时) |
| `[machines.<name>]` `alias` | 看板上显示这台机器用的别名,1 到 20 个显示列;只用于显示,在主机上设一次,每台电脑都生效 | [机器别名](machines.zh-CN.md#机器别名);看板和 `hub machine` 可以[替你设置](machines.zh-CN.md#设置别名或颜色) |
| `[machines.<name>]` `color` | 这台机器在看板上的颜色:16 个名称之一(例如 `violet`、`orange`),或 `#rrggbb`(默认由看板分配);在主机上设一次,每台电脑都生效 | [机器颜色](machines.zh-CN.md#机器颜色);看板和 `hub machine` 可以[替你设置](machines.zh-CN.md#设置别名或颜色) |
| `[facilitator]` `enabled`、`standup_at`、`approval_after_mins`、`impediment_after_hours`、`aging_after_hours`、`refine_below` | 提醒与障碍升级 | [Facilitator](facilitator-and-notifications.zh-CN.md#facilitator推动者) |
| `[notifications]` `enabled`、`command` | 桌面通知 | [通知](facilitator-and-notifications.zh-CN.md#通知) |
| `[backup]` `dir`、`interval_hours`、`keep` | 自动备份 | [备份与恢复](commands.zh-CN.md#备份与恢复) |
| `[ui]` `diff_command` | 按 `D` 时运行什么 | [查看改动](review-and-merge.zh-CN.md#查看改动) |
| `[ui]` `theme`、`locale`、`columns`、`details`、`animations`、`mouse`、`refresh_secs` | 看板在屏幕上的样子 | [看板的外观](#看板的外观) |
| `[keys]` | 看板的按键 | [按键](#按键) |
| `[boards.<slug>]` | 只用于一个看板的设置 | [单个看板的设置](#单个看板的设置) |

## 单个看板的设置

所有看板共用一个配置文件,但各仓库的分支和习惯不同。`[boards.<slug>]` 只修改一个看板的设置(`herdr-scrum boards` 会列出 slug):

```toml
[boards.my-repo]
workspace_mode = "worktree"

[boards.my-repo.worktree]
base_branch = "develop"
setup = "pnpm install"

[boards.my-repo.review]
agent = "codex"

[boards.my-repo.finalize]
agent = ""           # 这个看板接受后直接 Done,不启动收尾 Agent
```

- `worktree`、`review`、`finalize` 和 `facilitator` 按字段合并:看板没写的字段沿用全局设置。`dod` 和 `dor` 则整节替换全局设置。只有 `[dod] max_running` 不受影响,因为它管的是这台电脑:看板不能有自己的上限。
- 空字符串表示回到默认值,而不是沿用全局值:`finalize` 里写 `agent = ""` 会关闭门禁,`worktree` 里写 `setup = ""` 会关闭 setup,`base_branch = ""` 表示启动工作项时主检出所在的分支。
- `base_branch` 原来在 `[finalize]` 里,旧写法在全局和看板里都仍然有效。两节都写时以 `[worktree]` 为准;看板的设置始终优先于全局设置。
- 覆盖的 slug 不对应任何看板时,`doctor` 会给出警告。

## 看板的外观

```toml
[ui]
refresh_secs = 10   # 1..=300
mouse = true
theme = "default"   # 随终端背景;或 "dark"、"light"、"mono"
locale = "en"       # 或 "zh"
columns = ["backlog", "ready", "in-progress", "blocked", "review", "done"]
details = false     # true:打开看板就显示详情面板
animations = true   # false:卡片直接跳到另一列,进度条也不动
diff_command = "git diff {base}...{branch}"   # 按 `D` 时运行的命令
```

`[ui] columns` 设置列的显示子集与顺序;未知或重复名称会被忽略,空列表恢复默认六列。[`details`](board.zh-CN.md#详情)、`animations`([换列的卡片](board.zh-CN.md#换列的卡片)和[进度条上的亮光](board.zh-CN.md#进度条上的亮光))、[`mouse` 和 `refresh_secs`](board.zh-CN.md#鼠标撤销与刷新) 在看板一页说明。

### 配色

`[ui] theme` 设置 TUI 的配色:

| 取值 | 配色 |
|---|---|
| `"default"` | Tokyo Night,按终端的背景使用深色或浅色 |
| `"dark"` | 固定使用深色 |
| `"light"` | 固定使用浅色 |
| `"mono"` | 只用终端自己定义的颜色 |

使用 `default` 时,看板在打开时向终端查询一次背景色;在 Herdr 窗格里,由 Herdr 转告你的终端的回答。约十分之一秒内没有回答就使用深色。如果浅色终端里因此显示成深色(例如连接较慢),请设置 `"light"`。更换终端背景后,重新打开看板才会生效。未知名称按 `default` 处理。

### 语言

`[ui] locale = "zh"` 会本地化 TUI 界面:标题栏、卡片、详情(包括看板自己写进历史的备注)、页脚、帮助、表单、所有弹窗(包括站会、冲刺评审和回顾)、规划器自带的提示,以及看板自己的所有状态消息,包括启动、审核、返工和验收被拒绝的原因。你和 Agent 写的内容保持原样。看板在移动、返工、接受、解除阻塞、启动 Agent、派发工作项到另一台机器以及接收另一台机器的工作之后自己给出的提醒也使用中文,其中的路径、命令和来自别处的错误保持原样。消息里引用的来自 store、service、Git 和 Herdr 的其他详细错误仍为英文,和 CLI 一致;CLI 输出和写入 `docs/` 的文档也保持英文,便于 agent 解析。未知语言回退到英文。

## 按键

`[keys]` 可覆盖单字符动作键。动作名:`new_item`、`edit`、`move`、`start`、`review`、`rework`、`diff`、`prompt`、`done`、`block`、`unblock`、`rename`、`link`、`unlink`、`focus`、`plan`、`archive`、`rank_up`、`rank_down`、`mark`、`filter`、`clear_filter`、`reload`、`help`、`quit`、`sprint_start`、`sprint_edit`、`sprint_close`、`sprint_history`、`sprint_review`、`retro`、`standup`、`planner`、`toggle_cancelled`、`toggle_archived`、`toggle_details`、`toggle_expand`、`burndown`、`cfd`、`flow`、`swimlane`、`your_turn`、`depend`、`assign`、`follow_ups`、`boards`、`edit_config`、`push`。方向键、Enter、Esc、Ctrl-* 与详情滚动键保持固定。

`quit`(`q`)在不输入文字的地方和 `Esc` 一样逐层后退:看板上依次清除标记、过滤、展开的列、离开已关闭的冲刺视图,最后才退出;没有文字输入的浮层里关闭,选择框里取消,确认框里回答「否」。需要输入文字时,它就是字母。见[按键](board.zh-CN.md#按键)。

`toggle_expand`(`z`)展开当前列,或恢复全部列;展开时旁边两列保持原宽度,其余列隐藏,展开列里的卡片会多显示内容。见[列](board.zh-CN.md#列)和[展开的列里的卡片](board.zh-CN.md#展开的列里的卡片)。

名称不是动作名、值不是一个单字符字符串,或者这个键已经是另一个动作的,这一项就不生效。各列上方的那一行会逐项说明是哪一个、为什么,直到改好为止;`doctor` 也会说明。`workspace_mode` 这类应该写在第一个 `[...]` 之前的设置,会提示移到那里。两项设了同一个键时,只有一项得到它,另一个动作保留原来的键。

把一个动作移到别的键上以后,它原来的键就空出来了:设了 `edit = "x"`,`new_item` 就可以用 `e`。两个动作也可以互换按键,例如 `start = "e"` 加 `edit = "s"`。各项书写的先后没有影响。

有些动作是 0.4.0 版加的:`diff`(`D`)、`rework`(`w`)、`retro`(`T`)、`toggle_details`(`i`)、`toggle_expand`(`z`)、`your_turn`(`y`)、`boards`(`o`)、`depend`(`a`)、`follow_ups`(`O`)、`assign`(`M`)和 `edit_config`(`,`)。`flow`(`Q`)和 `push`(`>`)是 0.5.0 版加的。你把别的动作设在这些键上时,键归你,升级后新加了这样的动作也一样。后来加的那个动作这时没有按键,直到你给它另设一个;帮助(`?`)里会标为`未绑定`,并写明要设的名称。

```toml
[keys]
your_turn = "y"
boards = "o"
follow_ups = "O"
new_item = "n"
move = "m"
assign = "M"
start = "s"
review = "v"
done = "d"
push = ">"
filter = "/"
reload = "r"
edit_config = ","
help = "?"
quit = "q"
```
