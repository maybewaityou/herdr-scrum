# `item new` 字段说明

本文说明 `herdr-scrum item new` 创建工作时各字段的含义，分为三层：

1. **命令输入字段**：用户通过 CLI 参数提供的字段；
2. **落库后的 `Item` 字段**：存储层实际保存的完整结构；
3. **系统自动生成的字段**：不由用户直接输入，由创建流程或运行时填充。

---

## 一、命令入口与输入字段

创建入口：

```bash
herdr-scrum item new <TITLE> [flags]
```

- CLI 定义：`src/cli.rs:168` 的 `ItemNewArgs`
- 执行逻辑：`src/commands/item.rs:44` 的 `new_item()`

### 必填与核心字段

| 输入 | 对应存储 | 含义 | 默认 / 约束 |
|---|---|---|---|
| `<TITLE>`（位置参数） | `title` | 工作项标题，单行摘要 | 必填；`trim()` 后不能为空（`NewItem::validate`，`src/domain/item.rs:152`） |
| `--kind story\|task\|bug\|spike\|improvement` | `kind` | 工作项类型 | 默认 `task` |
| `--priority 1..5` | `priority` | 优先级，**数字越小越高** | 默认 `3`；范围 1..=5，clap 与 domain 双重校验 |
| `--points N` | `points` | 故事点估算 | 可空；上限 100（0 合法） |
| `--desc` / `--description` | `description` | 长描述：要做什么 | 可空，空串会被清洗成 `NULL`；可以以 `-` 开头 |
| `--accept` / `--acceptance` | `acceptance` | 验收标准：怎样算完成。每个 Markdown 列表项算一条，没有列表时整段算一条；Reviewer 逐条给结论 | 可空；可以以 `-` 开头 |

### 组织与分类字段

| 输入 | 对应存储 | 含义 |
|---|---|---|
| `--label TEXT`（可重复） | `labels` | 标签列表，落库时序列化成 JSON 数组 |
| `--external-ref TEXT` | `external_ref` | 外部系统引用，如 `github:owner/repo#123` |
| `--parent KEY` | `parent_id` | 父工作项（epic/子任务层级）。创建前先校验父项存在，创建后再调用 `set_parent()` 写入，并拒绝自指和成环（`src/store/sqlite/relations.rs:90`） |

### 时间与工作量字段

| 输入 | 对应存储 | 含义 |
|---|---|---|
| `--due YYYY-MM-DD` | `due_on` | 到期日。用 `jiff::Date` 严格解析，非法日期直接报错（`src/store/sqlite/items.rs:106`） |
| `--estimate MINUTES` | `estimate_minutes` | 预估耗时（分钟） |
| `--spent MINUTES` | `spent_minutes` | 已花费时间（分钟） |

### 冲刺归属

| 输入 | 含义 |
|---|---|
| `--sprint auto`（默认） | 有活跃冲刺就加入 `sprint_id`；没有则留在产品 Backlog（`sprint_id = NULL`） |
| `--sprint current` | 必须已有活跃冲刺，否则命令失败 |
| `--sprint backlog` | 强制不加入任何冲刺 |

注意：**`sprint` 与 `status` 是两个正交维度**。新建项无论是否进冲刺，状态都固定是 `Backlog`，之后再用 `item move` 推进。

### 运行时绑定

| 输入 | 含义 |
|---|---|
| `--from-context` | 从环境变量 `HERDR_PLUGIN_CONTEXT_JSON` 读取 Herdr 上下文，自动填 `workspace_id` / `pane_id` / `tab_id` / `agent_name`（`src/herdr/dto.rs:173` 的 `PluginContext`）。通常由 Herdr 插件调用时使用 |
| `--json` | 以 JSON 打印创建结果，便于 agent 消费 |

> **实现要点**
>
> - **状态与冲刺分离**：`create_item` 的 INSERT 里状态是硬编码的 `'backlog'`（`src/store/sqlite/items.rs:168`），冲刺只影响 `sprint_id`。这让「创建」成为一个纯粹、可预测的操作，状态推进全部走状态机。
> - **校验分两层**：CLI 用 clap 做范围校验，domain 的 `NewItem::validate` 再做一次空标题/优先级/点数校验，存储层还能兜底。对 agent 调用来说，错误会尽早、明确地暴露。
> - **`kind` 基本是分类维度**：代码里 `ItemKind` 主要参与显示、过滤和 TUI 表单，选择 story/task/bug/spike 不会改变状态机行为。`improvement` 是例外：它表示回顾行动项，`retro actions` 会列出它，冲刺规划器会建议把未完成的纳入下个冲刺。

---

## 二、落库后 `Item` 中的派生字段

`Item` 的完整结构在 `src/domain/item.rs:72`。创建时用户没有直接输入的字段，由系统填充：

| 字段 | 来源 / 含义 |
|---|---|
| `id` | SQLite 自增主键，内部用；对外主要用 `key` |
| `board_id` | 所属看板 id |
| `key` | 看板内人类可读编号，形如 `S-1`。生成逻辑是取该看板现有 `S-N` 的最大 N 再加 1（`src/store/sqlite/items.rs:151`） |
| `status` | 新建恒为 `backlog` |
| `sprint_id` | 由 `--sprint` 决定 |
| `workspace_id` / `pane_id` / `tab_id` / `agent_name` | Herdr 运行时绑定。默认 `NULL`，只有 `--from-context`、`item link` 或 `item start` 才填 |
| `blocked_by` | 阻塞来源：`agent` 或 `human`，由 `item block` 设置 |
| `created_at` / `updated_at` | UTC 的 RFC3339 时间戳（`%Y-%m-%dT%H:%M:%SZ`） |
| `completed_at` | 进入 `Done` 时写入 |
| `archived_at` | 软归档时间；列表默认隐藏，`--include-archived` 才显示 |
| `rank` | 同 `status + priority` 组内的手动排序位置，由 `item rank` 修改 |
| `parent_id` | 由 `--parent` 写入 |
| `awaiting_agent_work` | 内部状态，`#[serde(skip)]`，**不属于 JSON 契约**，不落库 |

排序规则统一是 `priority ASC, rank ASC, id ASC`（`src/store/sqlite/items.rs:237`），所以 `priority` 是首要排序键，`rank` 是同优先级内的微调。

---

## 三、创建过程中还发生了什么

`Store::create_item()`（`src/store/sqlite/items.rs:141`）在一个 SQLite 事务里完成：

1. `NewItem::validate()` 校验标题、优先级、点数；
2. 计算 `S-N` key 和 `created_at`；
3. 把 `labels` 序列化成 JSON；
4. `INSERT` 工作项，状态写死 `backlog`；
5. 写入一条 `created` 事件（`NULL -> backlog`，note 为标题）；
6. 提交事务后重新读回完整 `Item` 返回。

`--parent` 是**第二次独立调用** `set_parent()` 完成的（`src/commands/item.rs:96`），会额外记录 `parent_changed` 事件。命令在创建前会先检查父项是否存在（`src/commands/item.rs:73`），避免大部分失败场景。

> **实现要点**
>
> - **审计内置**：每个工作项从诞生起就有事件流，`created` 是第一条。`item show` 和站会/回顾报告都依赖这套 event 表，而不是仅仅读当前状态。
> - **key 不是全局 id**：`S-N` 按看板独立递增，所以跨看板 transfer 时会拿到目标看板的新 key。`id` 才是全局唯一，但它不稳定对外暴露。

---

## 四、一个典型例子

```bash
herdr-scrum item new "修复登录超时" \
  --kind bug \
  --priority 1 \
  --points 3 \
  --desc "登录 token 过期后没有刷新" \
  --accept "超时后自动刷新并回归测试通过" \
  --label auth --label backend \
  --external-ref github:owner/repo#123 \
  --estimate 90 --spent 30 \
  --due 2027-01-15 \
  --sprint auto \
  --parent S-3
```

创建完成后大致是：

```text
key=S-42  kind=bug  status=backlog  priority=P1  points=3pt
title=修复登录超时
sprint_id=<活跃冲刺 id，或 NULL>
parent_id=<S-3 的 id>
labels=["auth","backend"]
```

---

## 五、相关源码索引

| 主题 | 位置 |
|---|---|
| CLI 参数定义 | `src/cli.rs:168` |
| 创建命令执行 | `src/commands/item.rs:44` |
| `Item` / `NewItem` / 校验 | `src/domain/item.rs:72`、`src/domain/item.rs:133`、`src/domain/item.rs:152` |
| `ItemKind` / `BlockedBy` | `src/domain/item.rs:8`、`src/domain/item.rs:47` |
| 状态枚举 | `src/domain/status.rs:5` |
| `create_item` 实现 | `src/store/sqlite/items.rs:141` |
| key 生成 | `src/store/sqlite/items.rs:151` |
| `set_parent` | `src/store/sqlite/relations.rs:90` |
| 到期日校验 | `src/store/sqlite/items.rs:106` |
| 列表排序 | `src/store/sqlite/items.rs:237` |
| 插件上下文 | `src/herdr/dto.rs:173` |
