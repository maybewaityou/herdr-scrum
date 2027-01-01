# herdr-scrum

[English](README.md) | **简体中文**

一个面向 Agent 工作的轻量级个人 Scrum 看板,以 [Herdr](https://herdr.dev) 插件形式构建:你来规划和决定,编码 Agent 来干活。

> 中文文档是英文版的翻译。两者如有出入,以英文版为准。

- 终端里的六列看板:Backlog(待办)/ Ready(就绪)/ In Progress(进行中)/ Blocked(阻塞)/ Review(评审)/ Done(完成);另有带 `--json` 的 CLI 供 Agent 使用。
- 为工作项启动编码 Agent,在共享工作区或它自己的 Git worktree 里工作,并跟踪它的状态,看板关着也一样。
- Agent 完工时提交报告。**Done 默认由你决定**;可以先请另一个 Agent 审核,也可以让整个过程(直到合并)都不用你操作。
- 冲刺有目标、规划器、完成定义、燃尽图、速率和站会报告。
- 只在工作项需要你处理时通知你。

## 安装

需要 Herdr `>= 0.9.5`、Rust `1.89+`,以及 macOS 或 Linux。插件已发布到 Herdr 插件市场:

```bash
herdr plugin install maybewaityou/herdr-scrum --yes
```

`--yes`(简写 `-y`)跳过安装确认,`--ref vX.Y.Z` 固定版本。Herdr 从源码构建插件,但不会把它加进 `PATH`。想直接用 `herdr-scrum` 调用 CLI,建一次软链接即可(`~/.local/bin` 要在你的 `PATH` 里):

```bash
ln -s "$(herdr plugin list --plugin maybewaityou.scrum --json |
  jq -r '.result.plugins[0].plugin_root')/target/release/herdr-scrum" ~/.local/bin/
```

## 快速开始

1. 在 Herdr 里进入一个 Git 仓库,打开它的看板。最好为它设置[快捷键](docs/board.zh-CN.md#打开看板):

   ```bash
   herdr plugin action invoke maybewaityou.scrum.board
   ```

2. 按 `n` 新建工作项,用 `m` 把它移到 Ready,再按 `s` 启动 Agent。
3. Agent 报告完工后,工作项进入 Review。按 `D` 查看改动,按 `d` 接受,按 `w` 写明原因并退回。
4. 按 `S` 启动冲刺,按 `G` 在对话里规划冲刺。

| 按键 | |
|---|---|
| `h` `j` `k` `l`、Enter | 移动选择,查看工作项全文 |
| `n` `e` `m` | 新建、编辑、移动工作项 |
| `s` `f` `p` | 启动 Agent、跳到它那里、给它发消息 |
| `D` `v` `w` `d` | 查看改动、请人审核、退回、接受 |
| `y` `o` | 下一个等你处理的工作项、所有看板 |
| `/` `?` `q` | 过滤、全部按键、后退一层或退出 |

```bash
herdr-scrum item new "修复登录超时" --points 3
herdr-scrum item list
herdr-scrum item move S-1 ready
herdr-scrum item start S-1 --agent claude
herdr-scrum item show S-1
herdr-scrum item move S-1 done
herdr-scrum push                    # 推送已合并的工作,先确认一次
herdr-scrum sprint start --name sprint-1 --days 14 --goal "发布 M1"
herdr-scrum standup
herdr-scrum doctor                  # 检查各项设置是否正常
```

## 文档

| 页面 | 内容 |
|---|---|
| [看板](docs/board.zh-CN.md) | 快捷键、标题栏与卡片、[轮到你](docs/board.zh-CN.md#轮到你)、[所有看板](docs/board.zh-CN.md#所有看板)、[全部按键](docs/board.zh-CN.md#按键)、表单 |
| [命令](docs/commands.zh-CN.md) | [命令示例](docs/commands.zh-CN.md#命令示例)、选择看板、[依赖](docs/commands.zh-CN.md#依赖)、导入与导出、[备份](docs/commands.zh-CN.md#备份与恢复) |
| [冲刺](docs/sprints.zh-CN.md) | [规划器](docs/sprints.zh-CN.md#冲刺规划器)、目标、就绪定义、Sprint Review 与回顾 |
| [报告](docs/reports.zh-CN.md) | 站会、燃尽图、累积流图、速率、障碍 |
| [与 Agent 协作](docs/working-with-agents.zh-CN.md) | 启动 Agent、[工作区模式](docs/working-with-agents.zh-CN.md#工作区模式)、准备 worktree、任务简报、发消息、[Agent 技能](docs/working-with-agents.zh-CN.md#agent-技能) |
| [审核与合并](docs/review-and-merge.zh-CN.md) | 查看改动、[完成定义](docs/review-and-merge.zh-CN.md#完成定义definition-of-done)、审核、返工、合并、[不用你操作的流程](docs/review-and-merge.zh-CN.md#自动审核automatic-review)、[推送](docs/review-and-merge.zh-CN.md#推送已合并的工作) |
| [多台机器](docs/machines.zh-CN.md) | [支持的系统](docs/machines.zh-CN.md#支持的系统)、把几台电脑连在一起、哪些在线、[共享看板](docs/machines.zh-CN.md#共享看板)、[在另一台机器上打开看板](docs/machines.zh-CN.md#在另一台机器上打开看板)、[每台机器上的最新提交](docs/machines.zh-CN.md#每台机器上的基础分支)、[出问题时怎么办](docs/machines.zh-CN.md#出问题时) |
| [Facilitator 与通知](docs/facilitator-and-notifications.zh-CN.md) | 提醒、[会通知你什么](docs/facilitator-and-notifications.zh-CN.md#通知)、[后台定时任务](docs/facilitator-and-notifications.zh-CN.md#后台定时任务) |
| [配置](docs/configuration.zh-CN.md) | [全部设置](docs/configuration.zh-CN.md#全部设置)、[现在的值](docs/configuration.zh-CN.md#查看设置)、单个看板的设置、配色、语言、按键 |
| [更新与退回](docs/updating.zh-CN.md) | 更新、版本、[退回旧版本](docs/updating.zh-CN.md#退回旧版本)、卸载 |
| [开发](docs/development.zh-CN.md) | 构建、目录结构、检查、发布 |

新变化见 [CHANGELOG](CHANGELOG.md),术语的含义见 [GLOSSARY](GLOSSARY.md)。

## 安全

Herdr 插件是以你的用户身份运行的普通代码,可以调用完整的 Herdr CLI。安装第三方插件前请审查其清单和源码。

## 许可证

MIT,详见 [LICENSE](LICENSE)。
