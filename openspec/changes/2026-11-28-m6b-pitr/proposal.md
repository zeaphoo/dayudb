# Proposal: m6b-pitr

## Why

M6 的第一部分给了逻辑备份/恢复，但「恢复到任意时间点」需要变更日志：
没有日志就只能整库回滚到最后一次备份。PLAN 的 M6 验收明确要求「PITR 恢复到任意时间点」，
CDC 也是审计与增量同步的基础。

## What Changes

- 变更日志：每个写事务在提交时把缓冲区的每一条写（`set`/`delete`）追加到
  `/ns/main/db/main/!chg/{csn}/{seq}`，与数据在同一事务内提交（数据可见 ⇔ 日志存在）。
  CSN 单调递增，进程内分配并与提交串行化，保证日志顺序 == 提交顺序。
- `Database::changes(since_csn, limit)`：按 CSN 顺序读取日志（CDC 消费者与运维排查用）。
- `Database::current_csn()`：当前已提交的最大 CSN，作为物理基线的重放起点。
- `Database::apply_changes(entries)`：按顺序重放日志（原始 key/value），用于 PITR。
- CLI：`dayudb DIR --changes [--since N] [--limit N]`、`dayudb DIR --csn`。
- 新增 `crates/dayudb/tests/pitr.rs`：日志记录、物理基线 + 重放、按 CSN 截断重放。

**明确不做**：在线物理备份（需要 checkpoint/静默点）、日志压缩/归档、跨节点复制。
PITR 的基线仍然要求「离线目录拷贝」或后续的物理备份 change。

## Capabilities

### New Capabilities

- `change-log-and-pitr`：变更日志的写入语义、读取接口与重放（PITR）契约。

## Impact

- 写路径：每个写事务多一次 CSN 分配与 N 条日志写入；提交临界区多一把进程内锁。
- 存储：日志与数据同库，随数据增长；暂无清理/归档（记录为后续工作）。
- 兼容性：`CSN` 与日志 key 使用现有 `/!chg/` 布局，与 PLAN 的 key 规划一致。
