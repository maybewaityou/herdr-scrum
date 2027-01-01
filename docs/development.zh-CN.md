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
- `scripts/` — 插件窗格入口(`open-standup.sh`、`show-standup.sh`、`show-diff.sh`),列出 `src/` 各模块的 `modules.sh`,以及打印发布说明的 `release-notes.sh`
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

合并 `main` 时,如果那里已经有相同编号的版本,保留它,把你的版本改成下一个编号:文件名、列表里的那一行和它的测试都要改。

编号有缺漏或重复、文件没有列出或没有格式化时,`cargo test store::migrations` 会失败。`cargo fmt` 找不到这些文件,请用 `rustfmt --edition 2024 src/store/migrations/*.rs` 格式化。

## 检查

每个改动必须通过的检查、设计规则,以及哪种改动要更新哪一页,见 [`AGENTS.md`](../AGENTS.md)。

`cargo test --test integration docs` 只检查文档:每个链接指向的文件和标题都存在,每一页的中英文结构相同,README 链接到了每一页。

`scripts/slow-tests.sh` 运行测试并列出最慢的测试、各模块的用时和总和;`scripts/slow-tests.sh unit` 或 `scripts/slow-tests.sh integration` 只运行单元测试或只运行集成测试。

## 发布

本仓库是一个普通的 GitHub 仓库。添加 `herdr-plugin` topic,让 Herdr 市场索引能收录它,然后用户就可以这样安装:

```bash
herdr plugin install maybewaityou/herdr-scrum --yes
```

给 `vX.Y.Z` 打 tag 会触发 `.github/workflows/release.yml`,先审计依赖,再发布 GitHub release,说明取自 CHANGELOG 中该版本的一节。发布不含预编译包,因为 Herdr 从源码构建插件。

GitHub 的发布说明最多 125,000 个字符。一节超过这个长度时,说明里只有摘要,也就是第一个 `###` 标题之前的内容,再加上指向整节的链接。打 tag 之前想看说明,运行:

```bash
scripts/release-notes.sh v0.4.0
```

没有这个版本的一节,或者一节太长又没有摘要时,脚本会失败。

## 依赖

`cargo audit` 未发现漏洞或警告。日期与时间处理使用仍在积极维护的 [`jiff`](https://github.com/BurntSushi/jiff) 1.1,此前被 `RUSTSEC-2026-0543` 标记为无人维护的 `chrono` 依赖已被移除。
