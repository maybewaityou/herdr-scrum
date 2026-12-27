# Retrospective · m13-safe-start-and-merge

- Dates: 2026-12-26 → 2027-01-01
- State: closed
- Goal: 在任何看板上都能放心地启动和合并工作项
- Goal items done: 5/5
- Goal outcome: met — S-1 至 S-6 全部完成并合并
- Committed: 24 points
- Velocity: 24 points (6)
- Remaining at close: 0 points
- Completed items:
  - S-1 开发版默认不打开真实看板 (1 pts)
  - S-2 看板可以单独设置基础分支、合并、审核和工作区模式 (3 pts)
  - S-3 工作项从固定的 Base Branch 开始，并合并回它 (5 pts)
  - S-4 测试通过后才推进 Base Branch (5 pts)
  - S-5 Agent 用 Completion Report 报告完工 (5 pts)
  - S-6 启动 Agent 前准备好 worktree (5 pts)

## Impediments

1 blocked period(s), 0h in total:

- S-5 Agent 用 Completion Report 报告完工 — 0h by agent: agent blocked

## What went well

- 6 项中有 5 项一次通过。
- 接受之前逐项检查，发现 S-5 与 S-3 合并后无法编译，而且会漏发通知；两个问题都在合并前修好了。

## What to improve

- 升级数据库前程序不会自动备份。手动备份失败后，更新仍然继续了，好在数据没有受损。
- Agent 停在权限提示时没有通知，定时查看才发现。S-11、S-12 和 S-13 会解决。
- 没有启动 Reviewer，所以 DoD 里的“同步文档”一直没人确认。S-10 会解决。
- 5 点的工作项最多改了约 1,500 行，8 点的 S-10 太大，应该拆开。

## Action items

- [ ] S-14 升级数据库前自动备份
- [x] 把 S-10 拆成两项：S-16 自动运行 DoD 检查，S-10 自动审核并返工

Record each action with `herdr-scrum retro add-action --sprint m13-safe-start-and-merge "..."` so it lands in the Product Backlog.
