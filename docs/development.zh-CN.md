# 开发

[← README](../README.zh-CN.md) · [English](development.md) | **简体中文**

## 构建与运行

```bash
cargo build --release
./target/release/herdr-scrum doctor
herdr plugin link ~/Projects/herdr-scrum
herdr plugin action list --plugin maybewaityou.scrum
```

`herdr plugin link` 不会执行构建命令;请先自行构建二进制文件。

从 Herdr 打开看板,或运行:

```bash
./target/release/herdr-scrum board
```

调试构建(`cargo run`)会拒绝打开你的真实看板,因为打开时会迁移数据库 schema。请给它一个临时数据库:

```bash
T=$(mktemp -d) && mkdir "$T/state" "$T/config"
HERDR_PLUGIN_STATE_DIR="$T/state" HERDR_PLUGIN_CONFIG_DIR="$T/config" cargo run -- board
```

## 目录结构

- `herdr-plugin.toml` — Herdr 插件清单
- `scripts/` — 插件窗格入口(`open-standup.sh`、`show-standup.sh`、`show-diff.sh`),列出 `src/` 各模块的 `modules.sh`,打印发布说明的 `release-notes.sh`,以及运行一份集成测试的 `integration-shard.sh`
- `skills/herdr-scrum/` — 用于从 Agent 驱动看板的可移植 Agent Skill
- `src/domain/` — 看板/工作项/冲刺类型以及状态机
- `src/store/` — SQLite schema、迁移与仓储层
- `src/service/` — 启动、编辑和元数据徽章工作流
- `src/herdr/` — Herdr CLI 的类型化客户端
- `src/hub/` — 同步服务的 HTTP 客户端和事件流、连接码、保存令牌的文件、签名、消息和文件
- `src/tui/` — ratatui 看板
- `src/commands/` — CLI 子命令
- `docs/` — 这些页面(中英文各一份),以及设计的依据:[决策记录](adr)(英文)、[路线图](roadmap.md)和 [Scrum 指南 2020](scrum-guide-2020.zh-CN.md)。术语见 [`GLOSSARY.md`](../GLOSSARY.md)

要找该改的文件,先列出 `src/` 的每个模块是做什么的,可以列全部,也可以只列其中一个目录:

```bash
scripts/modules.sh
scripts/modules.sh service
```

每行是一个模块的路径,和它开头 `//!` 注释的第一句话(英文)。模块缺少这个注释时,有一个测试会失败。测试模块不列出。

看板的表单使用 ratatui 的 `Table` 对齐字段、每个下拉框使用 `List`、圆角 `Block` 边框以及居中的 `Create` 按钮。

## 数据库的新版本

schema v71 为止的步骤在 `src/store/migrations.rs` 里,保持不动。之后的每个版本只需要一个新文件和一行:

1. 新建 `src/store/migrations/v72.rs`,编号接着最后一个版本。开头的注释(英文)说明这个版本增加了什么,以及备份、恢复和给其他机器的副本是否包含它。

   ```rust
   //! v72 records the colour of an item. A backup, a restore and a copy have it.

   use rusqlite::Connection;

   use super::add_columns;

   pub(super) fn upgrade(conn: &Connection) -> Result<(), rusqlite::Error> {
       add_columns(conn, &[("item", "colour", "TEXT")])
   }
   ```

2. 在 `src/store/migrations.rs` 的 `versions!` 末尾加一行 `v72,`。程序的 schema 版本就是最后一行的编号。

升级中断后,下次会重新运行中断的那一步。所以每一步都要能用于已经有了部分改动的数据库:请使用 `add_columns`、`widen_check` 和 `IF NOT EXISTS`。

迁移的步骤不能给工作项增加历史记录(`item_event`),以前升级到 v15 的那一步这样做过。主机的版本较旧时,拿到副本的电脑会自己升级这份副本,而历史记录的编号必须和主机上的一样:主机的回答写明这个工作项最后一条记录的编号,另一台电脑拿它和自己的副本比较。如果升级时多加了一条,旧副本看上去就像已经有了那次修改,下一次编辑会从旧的内容开始。

合并 `main` 时,如果那里已经有相同编号的版本,保留它,把你的版本改成下一个编号:文件名、列表里的那一行和它的测试都要改。

编号有缺漏或重复、文件没有列出或没有格式化时,`cargo test store::migrations` 会失败。`cargo fmt` 找不到这些文件,请用 `rustfmt --edition 2024 src/store/migrations/*.rs` 格式化。

## 检查

每个改动必须通过的检查、设计规则,以及哪种改动要更新哪一页,见 [`AGENTS.md`](../AGENTS.md)。

`cargo test --test integration docs` 只检查文档:每个链接指向的文件和标题都存在,每一页的中英文结构相同,README 链接到了每一页。

`scripts/slow-tests.sh` 运行测试并列出最慢的测试、各模块的用时和总和;`scripts/slow-tests.sh unit` 或 `scripts/slow-tests.sh integration` 只运行单元测试或只运行集成测试。

测试通过 `HERDR_SCRUM_TEST_PID` 把自己进程的编号告诉它们启动的程序和替身。读到它的调试构建 `herdr-scrum` 会在那个进程不在以后自行结束,不管测试是怎么结束的,所以不会留下 `hub run`、`watch run` 或看板。发布版不读取这个变量。替身也在同一个进程不在以后结束,或者在测试删掉给它的目录时结束。

## 持续集成

`.github/workflows/ci.yml` 在每次推送到 `main` 和每个 pull request 时运行。各任务同时运行:

- **格式与 Clippy** — `cargo fmt --all -- --check` 和
  `cargo clippy --all-targets --locked -- -D warnings`。
- **单元测试** — `cargo test --bins --locked`。
- **集成测试** — `integration` 分成三份,用矩阵运行并设置 `fail-fast: false`,一份失败时其他
  两份仍会跑完。
- **发布构建** — `cargo build --release --locked`。
- **MSRV 1.89** — `cargo +1.89 check --all-targets --locked`。

每个会编译的任务都用 `actions/cache` 缓存 `target` 中依赖的编译结果。键里包含 Rust 版本、
`Cargo.lock` 的哈希和任务名(`github.job`)。保存缓存前,`scripts/ci-drop-own-output.sh` 会删掉
本仓库自己编译出来的文件,覆盖当前 Cargo 的布局和 Rust 1.89 使用的旧版布局,所以只缓存依赖。
缓存没有命中或无法恢复时,任务照常编译。

集成测试任务用 `scripts/integration-shard.sh N COUNT` 运行 `COUNT` 份中的第 `N` 份。脚本从
`cargo test --test integration --locked -- --list` 取测试名,排序后轮流分给各份,所以新加的
测试会自动归到某一份,不用在这里写名单。取不到列表、列表为空,或某一份会是空的时,脚本失败。
在本机运行其中一份:

```bash
scripts/integration-shard.sh 1 3
scripts/integration-shard.sh 1 3 --print   # 只列出这一份的测试
```

份数后面的参数会传给测试二进制,例如 `--test-threads=8`。

### 跳过 CI

把仓库变量 `SKIP_CI` 设为 `true`,所有任务都会跳过:

```bash
gh variable set SKIP_CI --body true
```

没有设置它,或设为其他值时,任务照常运行。通过 `workflow_dispatch`(Actions → CI → Run
workflow)手动运行时,这一次不看这个变量。恢复任务用:

```bash
gh variable set SKIP_CI --body false
```

在提交说明里写 `[skip ci]` 只跳过那一次提交的运行。

跳过有风险:有些问题只在 CI 的环境里才会出现。2027-01-01 就有两个问题因此进入 `main`:
Rust 1.89 编译失败的代码,以及因为运行器的 `/bin/sh` 是 dash 而不是 bash 而失败的测试代码。
跳过之前先在本地运行检查,或者之后手动运行一次工作流。

## 发布

本仓库是一个普通的 GitHub 仓库。添加 `herdr-plugin` topic,让 Herdr 市场索引能收录它,然后用户就可以这样安装:

```bash
herdr plugin install maybewaityou/herdr-scrum --yes
```

给 `vX.Y.Z` 打 tag 会触发 `.github/workflows/release.yml`,先审计依赖,再发布 GitHub release,说明取自 CHANGELOG 中该版本的一节。发布不含预编译包,因为 Herdr 从源码构建插件。

GitHub 的发布说明最多 125,000 个字符,按改写之后的文字计算。指向仓库文件的相对链接会改写成该版本标签下的完整地址,并保留锚点,这样在发布页上也能打开;完整的地址、只有锚点的链接和代码块、行内代码里的文字保持不变。一节超过这个长度时,说明里只有摘要,也就是第一个 `###` 标题之前的内容,再加上指向整节的链接。打 tag 之前想看说明,运行:

```bash
scripts/release-notes.sh v0.6.0
```

没有这个版本的一节,或者一节太长又没有摘要时,脚本会失败。

## 依赖

`cargo audit` 未发现漏洞或警告。日期与时间处理使用仍在积极维护的 [`jiff`](https://github.com/BurntSushi/jiff) 1.1,此前被 `RUSTSEC-2026-0543` 标记为无人维护的 `chrono` 依赖已被移除。
