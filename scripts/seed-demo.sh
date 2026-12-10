#!/usr/bin/env bash
# Seed a reproducible demo dataset for herdr-scrum and walk the full flow.
#
#   ./scripts/seed-demo.sh           # seed an empty database
#   ./scripts/seed-demo.sh --reset   # back up and wipe scrum.db first
#
# The board is resolved from the repo root (cwd), so this creates/uses the
# "herdr-scrum" board. All data stays in the local SQLite database.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BIN="${HERDR_SCRUM_BIN:-$ROOT/target/release/herdr-scrum}"
STATE="${HERDR_PLUGIN_STATE_DIR:-$HOME/.local/state/herdr/plugins/maybewaityou.scrum}"

cd "$ROOT"

scrum() { "$BIN" "$@"; }
step() { printf '\n── %s ──\n' "$1"; }
move() { scrum item move "$1" "$2" >/dev/null; echo "  $1 -> $2"; }

if [ "${1:-}" = "--reset" ]; then
  stamp=$(date +%Y%m%d-%H%M%S)
  mkdir -p "$STATE/backups"
  for f in scrum.db scrum.db-wal scrum.db-shm; do
    if [ -f "$STATE/$f" ]; then
      cp "$STATE/$f" "$STATE/backups/$f.$stamp"
    fi
  done
  rm -f "$STATE/scrum.db" "$STATE/scrum.db-wal" "$STATE/scrum.db-shm"
  echo "wiped database (backup: $STATE/backups/*.$stamp)"
fi

if [ "$(scrum item list --sprint all --json)" != "[]" ]; then
  echo "database already contains items; rerun with --reset to wipe and reseed" >&2
  exit 1
fi

step "Sprint 1: start"
scrum sprint start --name "Sprint 1 · 看板打磨" --days 14 \
  --goal "把看板从能用打磨到好用"

step "Sprint 1: create work items"
scrum item new "看板支持按标签过滤" --kind story --points 5 --priority 2 \
  --desc "按 label 过滤 Backlog 和冲刺内的卡片，过滤状态要能在切换 board 后保留。" \
  --accept "TUI 中按 l 打开标签过滤；选中标签后六列只显示匹配卡片；再按一次 Esc 清空。" \
  --label ui --label kanban
scrum item new "补齐 standup 的 Blocked 区块" --kind task --points 2 --priority 1 \
  --desc "standup 报告目前有 yesterday/today，缺少 blockers 区块。" \
  --accept "报告含 Blockers 小节，列出 blocked 卡片、阻塞方（agent/human）和原因。" \
  --label cli
scrum item new "关闭冲刺后徽章没有清理" --kind bug --points 3 --priority 1 \
  --desc "冲刺结转把卡片退回 Backlog 后，Herdr 侧栏仍显示旧的 scrum_status 徽章。" \
  --accept "关闭冲刺后所有结转卡片的 scrum_status/scrum_sprint 徽章同步刷新。" \
  --label badges
scrum item new "调研 herdr workspace 元数据 API" --kind spike --points 2 --priority 3 \
  --desc "确认 workspace/pane metadata 的读写限制、可见范围和刷新时机。" \
  --accept "输出一页结论：可写键上限、是否需要订阅事件、失败时的降级策略。" \
  --label research
scrum item new "导出 JSON 支持 sprint 过滤" --kind task --points 3 --priority 2 \
  --desc "export --format json 目前总是导出全部卡片。" \
  --accept "新增 --sprint current|backlog|all，默认 all，行为与 item list 一致。" \
  --label export
scrum item new "TUI 增加 sprint 筛选" --kind story --points 8 --priority 3 \
  --desc "看板顶部显示当前冲刺，但列表无法只看冲刺内或只看 Backlog。" \
  --accept "顶栏可切换 All/Current/Backlog 三种视图，重启后记住选择。" \
  --label tui
scrum item new "补充状态机单元测试" --kind task --points 2 --priority 4 \
  --desc "补齐允许/禁止的状态迁移组合，覆盖 Cancelled 回 Backlog。" \
  --accept "状态机矩阵每一格都有断言，cargo test 全部通过。" \
  --label tests
scrum item new "空标题应被拒绝" --kind bug --points 1 --priority 2 \
  --desc "item new 传入空白标题时会创建一张没有标题的卡片。" \
  --accept "标题 trim 后为空时返回校验错误，不写入数据库。" \
  --label validation
scrum item new "支持从 GitHub Issue 导入" --kind story --points 8 --priority 4 \
  --desc "读取仓库 Issue 列表，按 label 映射到 kind 和优先级。" \
  --accept "可预览导入结果；重复 external_ref 不会重复建卡。" \
  --label import --sprint backlog
scrum item new "完善 doctor 输出" --kind task --points 2 --priority 4 \
  --desc "doctor 目前只打印路径和计数，缺少数据库版本与 schema 状态。" \
  --accept "输出 schema 版本、WAL 状态、board/冲刺数量。" \
  --label cli --sprint backlog

step "Sprint 1: walk the workflow"
move S-2 ready
move S-1 ready
move S-1 in-progress
move S-3 ready
move S-3 in-progress
scrum item block S-3 --reason "等待 herdr 0.10 暴露 workspace metadata"
move S-5 ready
move S-5 in-progress
move S-5 review
move S-7 ready
move S-7 in-progress
move S-7 review
move S-7 done
move S-6 ready
move S-8 ready
move S-8 cancelled

step "dry-run: start a Ready item as workspace + agent"
scrum item start S-2 --dry-run

step "item history"
scrum item show S-7

step "sync agent states and badges"
scrum sync

step "daily standup"
scrum standup --since 7d

step "export the board"
mkdir -p /tmp/herdr-scrum-demo
scrum export --format md --out /tmp/herdr-scrum-demo/board-sprint1.md

step "Sprint 1: summary and close"
scrum sprint current
scrum sprint close

step "Sprint 2: start and plan fresh work"
scrum sprint start --name "Sprint 2 · 演示冲刺" --days 14 \
  --goal "验证冲刺结转、速度统计和阻塞回流"
scrum item new "看板空状态提示优化" --kind story --points 3 --priority 3 \
  --desc "六列全空时给出下一步提示，而不是六块空白。" \
  --accept "空列显示引导文案；新建第一张卡后提示消失。" --label ui
scrum item new "补一版 README 截图" --kind task --points 2 --priority 2 \
  --desc "README 只有文字说明，新用户不知道看板长什么样。" \
  --accept "README 增加 board 和 standup 两张截图及对应快捷键。" --label docs
scrum item new "TUI 在窄终端下列错位" --kind bug --points 3 --priority 1 \
  --desc "终端宽度小于 90 列时，第六列会换行到下一屏。" \
  --accept "宽度不足时自动折叠为横向滚动或简化列头，不换行。" --label tui
scrum item new "评估冲刺结转规则" --kind spike --points 2 --priority 3 \
  --desc "确认 Blocked 卡片关闭冲刺时应该退回 Backlog 还是保留阻塞信息。" \
  --accept "给出规则建议并补一条测试。" --label process
scrum item new "导出文件带时间戳" --kind task --points 2 --priority 4 \
  --desc "多次导出会覆盖同名文件，难以对比历史。" \
  --accept "默认文件名包含 YYYYMMDD-HHMMSS；--out 显式指定时保持原样。" --label export

move S-11 ready
move S-11 in-progress
move S-12 ready
move S-13 ready
move S-13 in-progress
move S-13 review
move S-14 ready
move S-14 in-progress
scrum item block S-14 --reason "需要先确认结转是否覆盖 Blocked 项"
move S-15 ready

step "final state"
scrum sprint current
scrum item list

printf '\nDone. Open the board with prefix+alt+s, or run: %s board\n' "$BIN"
