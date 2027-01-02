# 配置

[← README](../README.zh-CN.md) · [English](configuration.md) | **简体中文**

## 配置文件

设置写在 `~/.config/herdr/plugins/config/maybewaityou.scrum/config.toml` 里;设置了 `HERDR_PLUGIN_CONFIG_DIR` 时,在它指定的目录里。`herdr-scrum doctor` 会打印这个目录。没有写的设置使用默认值。

在看板上按 `,`,会用[你的编辑器](board.zh-CN.md#使用编辑器)打开这个文件,关闭编辑器后改动马上生效。文件还不存在时,打开的是一份模板,最常用的设置都写在里面并且注释掉了;有改动才会留下这个文件。已经有配置文件时,[`config template`](#查看设置) 会打印同样的内容。在[其他机器的看板](machines.zh-CN.md#在另一台机器上打开看板)上按 `,`,打开的也是你面前这台电脑的配置文件。

- 只要有一个名称不认识或有别的错误,整个文件就无效。命令会给出警告,你自己运行的命令仍使用内置默认值。自动运行的步骤会暂停和设置有关的部分:从启动队列派发工作项和选机器、在本机启动排队的工作项、上报基础分支、自动审核、合并队列、完成定义的校验和提前准备。配置文件刚变得不可读时已经打开的标签页,以及正要开始的返工,也不会用默认值继续:它会说明原因,交回自己的名额,留给下一次同步继续。下一次同步会关掉那个标签页。消息照常收发,已到达的完工报告照常接入,电脑也保持在线;配置改好后,下一次同步自动继续。已经打开的看板保留原来的设置,并在各列上方说明错在哪一行、派发已暂停,直到改好为止。`doctor` 也会说明错在哪里。
- `[keys]` 里写错名称或值时,只是这一项[不生效](#按键):看板和 `doctor` 会给出警告,文件里的其余设置照常生效。
- `[小节]` 下面的内容,直到下一个小节为止,都属于这个小节。所以 `workspace_mode` 这类不属于任何小节的设置,要写在第一个 `[...]` 之前。如果在文件开头插入了一个小节,后面的设置位置就不对了,提示会说明其中一个设置现在在哪个小节里、应该移到哪里。
- 命令每次运行都会读取配置文件。`[ui]` 里的 `theme`、`locale`、`mouse`、`refresh_secs`、`columns` 和 `details` 只在打开看板时读取,其余设置在每次刷新时重新读取。按 `,` 改了这几项时,看板会说明要重新打开才生效。

## 查看设置

```bash
herdr-scrum config list                      # 全部设置
herdr-scrum config list machines             # 一节
herdr-scrum config list review.auto_done     # 一项
herdr-scrum --board my-repo config list      # 对一个看板有效的值
herdr-scrum config template                  # 新文件的内容,可以从中抄需要的段落
```

这两个命令不改任何东西。`config list` 列出每个设置可以是什么、默认值和现在的值:

```text
[review] max_rework
  自动审核最多连续退回一个工作项多少次
  可以是：0 或更大 · 默认：2
  现在：1 ([boards.my-repo])
```

- 括号里是这个值从哪里来:默认值、`config.toml`,或者用 `--board` 指定的看板自己的小节;接入的看板按它在本机的 slug 或主机上的名称找(见[单个看板的设置](#单个看板的设置))。不带 `--board` 时列出对所有看板有效的值,各看板自己的设置列在 `[boards.<slug>]` 里。
- 它只知道这台电脑的设置,对其他机器的看板也一样。从那里派发来的工作项会[带来一部分设置](machines.zh-CN.md#工作项怎样在那里启动)。
- 生效的值和写的不一样时,两个都会列出:`现在：300 (config.toml; 那里写的是 1000)`。
- 像 `[machines.<name>]` 这样名称由你定的小节,会列出能设置什么,下面是已经给每一台设置的值。`config list machines.mini` 列出其中一台的全部设置。
- 配置文件读不了时,它会说明原因和行号,列出各项设置和默认值,并以错误状态结束。
- 说明就是下面表格里的文字,语言和[看板](#语言)一样。`--json` 的字段名不随语言变化。
- 命令和参数按文件里的原样显示。这些设置里没有密钥:[同步服务](machines.zh-CN.md)的令牌和密钥不在这个文件里。

## 全部设置

| 设置 | 可以是 | 默认 | 用途 | 详见 |
|---|---|---|---|---|
| `default_board` | `herdr-scrum boards` 列出的 slug 或编号 | 无 | 命令不带 `--board` 时使用的看板;不设置时使用当前仓库的看板 | [选择看板](commands.zh-CN.md#选择看板) |
| `default_sprint_days` | 1 到 31 | `14` | 新冲刺有多少天 | [冲刺](sprints.zh-CN.md#时间盒范围与流动) |
| `default_agent_kind` | 一种 Agent,例如 `"claude"`、`"codex"` 或 `"pi"` | `"claude"` | 启动哪种 Agent | [Agent 类型与参数](working-with-agents.zh-CN.md#agent-类型与参数) |
| `[agent_args]` `<kind>` | 字符串列表,例如 `["--dangerously-skip-permissions"]` | `[]` | 这种 Agent 启动时带的参数 | [Agent 类型与参数](working-with-agents.zh-CN.md#agent-类型与参数) |
| `[extra_agent_args.<kind>]` `easy` | 字符串列表,例如 `["--effort", "medium"]` | `[]` | 这种 Agent 做简单的工作项时再加的参数 | [再加的参数](working-with-agents.zh-CN.md#extra-agent-args) |
| `[extra_agent_args.<kind>]` `medium` | 字符串列表 | `[]` | 同上,用于中等难度或没有写难度的工作项 | [再加的参数](working-with-agents.zh-CN.md#extra-agent-args) |
| `[extra_agent_args.<kind>]` `hard` | 字符串列表 | `[]` | 同上,用于困难的工作项 | [再加的参数](working-with-agents.zh-CN.md#extra-agent-args) |
| `[extra_agent_args.<kind>]` `review` | 字符串列表 | `[]` | 同上,用于审核者,不看难度 | [再加的参数](working-with-agents.zh-CN.md#extra-agent-args) |
| `[extra_agent_args.<kind>]` `finalize` | 字符串列表 | `[]` | 同上,用于收尾 Agent,不看难度 | [再加的参数](working-with-agents.zh-CN.md#extra-agent-args) |
| `workspace_mode` | `"shared"`、`"per-item"` 或 `"worktree"` | `"shared"` | Agent 在哪里工作:每项一个标签页、每项一个工作区,或每项一个 Git worktree | [工作区模式](working-with-agents.zh-CN.md#工作区模式) |
| `agent_language` | `"en"`、`"zh"` 或其他语言的名称 | `"en"` | 任务简报和 Agent 回复的语言 | [语言](working-with-agents.zh-CN.md#语言) |
| `[start]` `prompt_template` | 带占位符的文本,例如 `"{key}: {title}"` | 无 | 用自己的任务简报代替内置的 | [任务简报](working-with-agents.zh-CN.md#任务简报) |
| `[start]` `prompt_template_file` | 一个文件的路径 | 无 | 同上,从文件读取;两项只能设置一项 | [任务简报](working-with-agents.zh-CN.md#任务简报) |
| `[worktree]` `base_branch` | 一个分支,例如 `"main"` 或 `"origin/main"` | 无 | 工作项从哪个分支开始、合并回哪里;不设置时是主检出所在的分支 | [基础分支](working-with-agents.zh-CN.md#基础分支) |
| `[worktree]` `setup` | 一条 shell 命令,例如 `"pnpm install"` | 无 | 启动 Agent 之前怎样准备 worktree | [准备 worktree](working-with-agents.zh-CN.md#准备-worktree) |
| `[worktree]` `setup_timeout_secs` | 1 到 7200 | `600` | `setup` 最多运行多少秒,复制 `.worktreeinclude` 列出的文件也一样 | [准备 worktree](working-with-agents.zh-CN.md#准备-worktree) |
| `[review]` `agent` | 一种 Agent,例如 `"codex"` | 与 `default_agent_kind` 相同 | 默认的审核者 | [Agent 审核](review-and-merge.zh-CN.md#agent-审核) |
| `[review]` `fallback_agent` | 一种 Agent,例如 `"pi"` | 无 | Codex 额度不够时由谁审核 | [Codex 额度不够时](review-and-merge.zh-CN.md#fallback) |
| `[review]` `auto` | `true` 或 `false` | `false` | 报告完工的工作项是否自动校验、审核和退回返工 | [自动审核](review-and-merge.zh-CN.md#自动审核automatic-review) |
| `[review]` `max_rework` | 0 或更大 | `2` | 自动审核最多连续退回一个工作项多少次 | [自动审核](review-and-merge.zh-CN.md#自动审核automatic-review) |
| `[review]` `auto_done` | `true` 或 `false` | `false` | 审核者批准的工作项是否自动接受 | [自动接受](review-and-merge.zh-CN.md#自动接受automatic-acceptance) |
| `[finalize]` `agent` | 一种 Agent,例如 `"claude"` | 无 | 由谁测试和合并你接受的工作项;不设置时接受后直接 Done | [接受与合并](review-and-merge.zh-CN.md#接受与合并) |
| `[finalize]` `merge_args` | 字符串列表,例如 `["--ff-only"]` | `["--no-ff"]` | 合并到基础分支的 `git merge` 带的参数 | [接受与合并](review-and-merge.zh-CN.md#接受与合并) |
| `[finalize]` `prepare_ahead` | `true` 或 `false` | `false` | 一项合并时是否提前准备下一项 | [提前准备下一项](review-and-merge.zh-CN.md#提前准备下一项) |
| `[finalize]` `base_branch` | 一个分支,例如 `"main"` | 无 | `[worktree] base_branch` 原来的位置;两处都设置时以那里为准 | [单个看板的设置](#单个看板的设置) |
| `[agent_tests]` `max_mins` | 1 到 1440 | `60` | Agent 用 `item test`、`item review test` 或 `item finalize test` 在后台运行命令时,看板最多等多少分钟;按运行命令的那台机器自己的设置算 | [Agent 在后台等的命令](working-with-agents.zh-CN.md#item-test) |
| `[dod]` `items` | 列表,例如 `[{ text = "Tests pass", check = "cargo test" }]` | `[]` | 每个 Done 工作项必须满足什么,以及校验它的 shell 命令(可以没有) | [完成定义](review-and-merge.zh-CN.md#完成定义definition-of-done) |
| `[dod]` `enforce` | `"off"`、`"warn"` 或 `"block"` | `"warn"` | 是否运行这些校验,以及没通过时只警告还是不允许 Done | [完成定义](review-and-merge.zh-CN.md#完成定义definition-of-done) |
| `[dod]` `timeout_secs` | 1 到 7200 | `600` | 每条校验最多运行多少秒 | [完成定义](review-and-merge.zh-CN.md#完成定义definition-of-done) |
| `[dod]` `max_running` | 1 或更大 | 无 | 这台电脑最多同时校验几个工作项,所有看板合在一起算;不设置时不限制 | [校验队列](review-and-merge.zh-CN.md#校验队列check-queue) |
| `[dor]` `require_acceptance` | `true` 或 `false` | `false` | Ready 工作项是否必须有验收标准 | [就绪定义](sprints.zh-CN.md#就绪定义definition-of-ready与-backlog-细化) |
| `[dor]` `require_points` | `true` 或 `false` | `false` | Ready 工作项是否必须有估算 | [就绪定义](sprints.zh-CN.md#就绪定义definition-of-ready与-backlog-细化) |
| `[dor]` `require_description` | `true` 或 `false` | `false` | Ready 工作项是否必须有描述 | [就绪定义](sprints.zh-CN.md#就绪定义definition-of-ready与-backlog-细化) |
| `[dor]` `require_dependencies_done` | `true` 或 `false` | `false` | Ready 工作项是否不能再等待未完成的依赖 | [就绪定义](sprints.zh-CN.md#就绪定义definition-of-ready与-backlog-细化) |
| `[dor]` `max_points` | 0 或更大 | 无 | Ready 工作项最多多少点;更大的要先拆分 | [就绪定义](sprints.zh-CN.md#就绪定义definition-of-ready与-backlog-细化) |
| `[dor]` `enforce` | `"off"`、`"warn"` 或 `"block"` | `"warn"` | 是否使用这些规则,以及不满足时只警告还是不允许 Ready | [就绪定义](sprints.zh-CN.md#就绪定义definition-of-ready与-backlog-细化) |
| `[sprint]` `auto_close` | `true` 或 `false` | `false` | 冲刺过了最后一天是否自动关闭 | [时间盒、范围与流动](sprints.zh-CN.md#时间盒范围与流动) |
| `[sprint]` `forecast_sprints` | 1 到 20 | `3` | 预测取最近几个已关闭冲刺的平均值 | [时间盒、范围与流动](sprints.zh-CN.md#时间盒范围与流动) |
| `[sprint_planner]` `skills` | `"auto"`、`"off"`、`"mattpocock"` 或 `"superpowers"` | `"auto"` | 规划器采用哪一套已安装的工作流 | [需求工作流技能](sprints.zh-CN.md#需求工作流技能) |
| `[sprint_planner]` `backend` | `"pi"`、`"claude"`、`"codex"` 或 `"omp"` | `"pi"` | 规划器运行什么 | [规划后端](sprints.zh-CN.md#规划后端) |
| `[sprint_planner]` `command` | 一个程序,例如 `"my-agent"` | 无 | 没有设置 `backend` 时规划器运行什么 | [规划后端](sprints.zh-CN.md#规划后端) |
| `[sprint_planner]` `args` | 字符串列表,例如 `["--print", "--session", "{session}"]` | `pi` 的参数 | 没有设置 `backend` 时 `command` 带的参数 | [规划后端](sprints.zh-CN.md#规划后端) |
| `[sprint_planner]` `timeout_secs` | 1 到 3600 | `180` | 规划器回答一次最多用多少秒 | [规划后端](sprints.zh-CN.md#规划后端) |
| `[sprint_review]` `tag` | `true` 或 `false` | `false` | 关闭冲刺时是否打 Git tag | [Sprint Review](sprints.zh-CN.md#sprint-review) |
| `[sprint_review]` `tag_prefix` | 文本,例如 `"sprint/"` | `"sprint/"` | tag 里冲刺名称前面的部分 | [Sprint Review](sprints.zh-CN.md#sprint-review) |
| `[wip_limits]` `in_progress` | 0 或更大 | 无 | 一台机器上最多几个工作项进行中;超过时移动、启动和解除阻塞会警告,排队的工作项会等待 | [容量与 WIP 上限](sprints.zh-CN.md#容量与-wip-上限)、[排队启动](working-with-agents.zh-CN.md#排队启动) |
| `[wip_limits]` `review` | 0 或更大 | 无 | 最多几个工作项在评审中;超过时移动会警告 | [容量与 WIP 上限](sprints.zh-CN.md#容量与-wip-上限) |
| `[wip_limits.machines]` `<name>` | 0 或更大 | 与 `in_progress` 相同 | 这台机器自己的上限,代替 `in_progress` | [容量与 WIP 上限](sprints.zh-CN.md#容量与-wip-上限) |
| `[machines.<name>]` `priority` | 1 到 5 | `3` | 哪台机器先接新的工作项:1 最先,5 最后 | [哪些机器接新的工作项](machines.zh-CN.md#哪些机器接新的工作项) |
| `[machines.<name>]` `assign` | `true` 或 `false` | `true` | 这台机器是否接新的工作项 | [哪些机器接新的工作项](machines.zh-CN.md#哪些机器接新的工作项) |
| `[machines.<name>]` `max_difficulty` | `"easy"`、`"medium"` 或 `"hard"` | 无 | 这台机器最难接受哪一档;不设置时都接受 | [哪些机器接新的工作项](machines.zh-CN.md#哪些机器接新的工作项) |
| `[machines.<name>]` `hand_over_after_mins` | 1 或更大 | 无 | 离线多少分钟以后,由其他机器接着做它的工作项;不设置时从不转交 | [机器离线太久时](machines.zh-CN.md#机器离线太久时) |
| `[machines.<name>]` `alias` | 最多 20 个显示列的名称,例如 `"Mac mini"` | 无 | 看板上显示这台机器用的别名,只用于显示;在主机上设一次,每台电脑都生效 | [机器别名](machines.zh-CN.md#机器别名);看板和 `hub machine` 可以[替你设置](machines.zh-CN.md#设置别名或颜色) |
| `[machines.<name>]` `color` | 16 个名称之一,例如 `"violet"`、`"orange"`,或任意颜色,例如 `"#a98bfb"` | 由看板分配 | 这台机器在看板上的颜色;在主机上设一次,每台电脑都生效 | [机器颜色](machines.zh-CN.md#机器颜色);看板和 `hub machine` 可以[替你设置](machines.zh-CN.md#设置别名或颜色) |
| `[machines.<name>]` `may_change` | `true` 或 `false` | `false` | 这台机器是否可以修改这台电脑的看板;只有主机会看这一项 | [哪些机器可以修改看板](machines.zh-CN.md#哪些机器可以修改看板) |
| `[facilitator]` `enabled` | `true` 或 `false` | `false` | 是否提醒你和升级障碍 | [Facilitator](facilitator-and-notifications.zh-CN.md#facilitator推动者) |
| `[facilitator]` `standup_at` | 本地时间,例如 `"08:45"`,或 `"off"` | `"09:00"` | 每天什么时候发站会摘要 | [Facilitator](facilitator-and-notifications.zh-CN.md#facilitator推动者) |
| `[facilitator]` `approval_after_mins` | 1 到 10080 | `10` | Agent 等待你确认多少分钟以后升级 | [Facilitator](facilitator-and-notifications.zh-CN.md#facilitator推动者) |
| `[facilitator]` `impediment_after_hours` | 1 到 720 | `4` | 障碍持续多少小时以后升级 | [Facilitator](facilitator-and-notifications.zh-CN.md#facilitator推动者) |
| `[facilitator]` `aging_after_hours` | 0 到 720 | `48` | 工作项在进行中或评审中停留多少小时以后提醒;0 表示从不提醒 | [Facilitator](facilitator-and-notifications.zh-CN.md#facilitator推动者) |
| `[facilitator]` `refine_below` | 0 或更大 | `3` | 能启动的 Ready 工作项少于几个时提醒你细化 Backlog;0 表示从不提醒 | [Facilitator](facilitator-and-notifications.zh-CN.md#facilitator推动者) |
| `[notifications]` `enabled` | `true` 或 `false` | `false` | 工作项需要你时是否发桌面通知 | [通知](facilitator-and-notifications.zh-CN.md#通知) |
| `[notifications]` `command` | 一个程序,例如 `"my-notifier"` | 无 | 用什么显示通知(参数是标题和正文),代替 `osascript` 或 `notify-send` | [通知](facilitator-and-notifications.zh-CN.md#通知) |
| `[backup]` `dir` | 一个目录的路径 | 无 | 自动备份存到哪里;不设置时没有自动备份 | [备份与恢复](commands.zh-CN.md#备份与恢复) |
| `[backup]` `interval_hours` | 1 到 720 | `24` | 两次自动备份至少相隔多少小时 | [备份与恢复](commands.zh-CN.md#备份与恢复) |
| `[backup]` `keep` | 1 到 100 | `7` | 每个看板保留几份自动备份 | [备份与恢复](commands.zh-CN.md#备份与恢复) |
| `[ui]` `diff_command` | 一条带占位符的 shell 命令 | `"git diff {base}...{branch}"` | 按 `D` 时用什么显示工作项的改动 | [查看改动](review-and-merge.zh-CN.md#查看改动) |
| `[ui]` `theme` | `"default"`、`"dark"`、`"light"` 或 `"mono"` | `"default"` | 看板的配色;默认随终端背景 | [配色](#配色) |
| `[ui]` `locale` | `"en"` 或 `"zh"` | `"en"` | 看板和 `config list` 的语言 | [语言](#语言) |
| `[ui]` `columns` | 由默认值里的名称组成的列表,可以只写一部分,按你要的顺序 | `["backlog", "ready", "in-progress", "blocked", "review", "done"]` | 看板有哪些列 | [看板的外观](#看板的外观) |
| `[ui]` `details` | `true` 或 `false` | `false` | 打开看板时是否显示详情面板 | [详情](board.zh-CN.md#详情) |
| `[ui]` `animations` | `true` 或 `false` | `true` | 卡片是否滑到另一列,进度条上是否有亮光移动 | [看板的外观](#看板的外观) |
| `[ui]` `mouse` | `true` 或 `false` | `true` | 看板是否可以用鼠标操作 | [鼠标、撤销与刷新](board.zh-CN.md#鼠标撤销与刷新) |
| `[ui]` `refresh_secs` | 1 到 300 | `10` | 看板每隔多少秒重新检查一次变化 | [鼠标、撤销与刷新](board.zh-CN.md#鼠标撤销与刷新) |
| `[keys]` `<action>` | 一个字符,不能和其他动作相同 | 该动作原来的键 | 看板上一个动作的按键 | [按键](#按键) |
| `[boards.<slug>]` | `workspace_mode`,以及 `[worktree]`、`[review]`、`[finalize]`、`[facilitator]`、`[dod]` 和 `[dor]` 里的设置,`max_running` 除外 | 与所有看板相同 | 只用于一个看板的设置 | [单个看板的设置](#单个看板的设置) |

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
- 接入的另一台机器的看板有两个名称:它在这台电脑上的 slug(`herdr-scrum boards` 会列出),以及它在主机上的名称。用任一名称写的 `[boards.<slug>]` 都算这块看板的,`config list --board` 也一样。两个名称都写了同一个字段时,用本机 slug 下的那个,和主机派发来的工作项一样;`config list` 会写明值来自哪一节。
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

`[ui] locale = "zh"` 会本地化 TUI 界面:标题栏、卡片、详情(包括看板自己写进历史的备注)、页脚、帮助、表单、所有弹窗(包括站会、冲刺评审和回顾)、规划器自带的提示,以及看板自己的所有状态消息,包括启动、审核、返工和验收被拒绝的原因。你和 Agent 写的内容保持原样。看板在移动、返工、接受、解除阻塞、启动 Agent、派发工作项到另一台机器以及接收另一台机器的工作之后自己给出的提醒也使用中文,其中的路径、命令和来自别处的错误保持原样。消息里引用的来自 store、service、Git 和 Herdr 的其他详细错误仍为英文,和 CLI 一致;CLI 输出和写入 `docs/` 的文档也保持英文,便于 agent 解析;只有 [`config list`](#查看设置) 用看板的语言说明各项设置。未知语言回退到英文。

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
