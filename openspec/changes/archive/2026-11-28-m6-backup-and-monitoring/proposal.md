# Proposal: m6-backup-and-monitoring

## Why

M6 的运维能力目前只有「数据目录独占锁 + Fjall journal 崩溃恢复」。用户无法备份、无法观察实例状态：
`pg_stat_activity` 不存在，`dayudb` CLI 只能执行 SQL，没有备份/恢复入口。
一旦误删数据或需要迁移，只能停机拷贝文件（且必须保证没有写事务）。

本 change 交付 M6 中可在线完成的部分：逻辑备份/恢复与监控视图。
物理备份、PITR、在线 DDL 另立 change（见「明确不做」）。

## What Changes

- `Database::dump()` / `Database::restore()`：
  - 导出为可读 SQL（角色、序列、表结构、数据、索引、外键、RLS、视图、授权、所有权），
    读事务快照保证一致性；
  - 恢复时整份脚本在单个事务内执行，失败整体回滚，序列 `setval` 在提交后补齐。
- CLI：`dayudb <dir> --backup FILE` / `dayudb <dir> --restore FILE`。
- 监控视图：`pg_stat_activity`（会话 pid、用户、状态、当前查询、启动时间，
  数据来自进程内活动登记表）与 `pg_stat_user_tables`（`n_live_tup` 实时统计）。
- 新增 `crates/dayudb/tests/m6.rs`。

**明确不做**（后续 change）：

- 物理备份/基础备份与 PITR（需要 checkpoint/静默点与变更日志重放）。
- 在线 DDL（当前 `ALTER TABLE` 持表排他锁）。
- 变更日志 CDC、审计日志、`pg_stat_statements` 累计统计。

## Capabilities

### New Capabilities

- `backup-and-monitoring`：逻辑备份/恢复语义与监控视图契约。

## Impact

- 新增公开 API：`dayudb::dump`、`dayudb::restore`、`Database::dump/restore`。
- 新增 CLI 参数：`--backup`、`--restore`。
- 监控视图数据来自进程内登记表，重启后清空（与 PostgreSQL 统计视图一致）。
- 备份是逻辑导出，不复制 Fjall 文件，因此可以跨版本迁移（受 SQL 兼容性约束）。
