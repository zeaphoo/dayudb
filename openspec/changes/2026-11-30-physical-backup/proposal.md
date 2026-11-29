# Proposal: physical-backup

## Why

逻辑备份（`--backup dump.sql`）恢复时要重新解析 SQL、逐行插入、重建索引，大库非常慢。
PLAN 的 R6 还写着「在线物理备份」，但 Fjall 没有 checkpoint API：直接拷贝数据目录会与
后台 compaction 竞争，得到撕裂的文件集。

## What Changes

采用**KV 级物理快照**：从单个读快照导出全部原始 KV（不是文件拷贝），恢复时批量写回。

- **在线**：备份期间读写都继续，不需要写屏障；服务端可执行
  `BACKUP SNAPSHOT TO 'file'`（仅超级用户）。
- **文件格式**：magic + version + `base_csn` + 长度前缀的 KV 条目 + 尾部计数与 SHA-256；
  校验失败拒绝恢复。大小端与存储无关，恢复要求同版本格式。
- **恢复**：目标目录必须为空；先写 `目标.restore-<pid>` 临时目录，成功后原子改名；
  失败不会留下半个目标库。
- **PITR**：快照记录 `base_csn`；`export_changes` 导出 CSN 之后的变更（可按 `--to-csn` 截断），
  `replay_changes` 重放到恢复后的库，并把变更写回 `!chg/`、推进 CSN 水位。
- **CLI**：`--physical-backup`、`--physical-restore`、`--verify-backup`、
  `--export-changes`、`--replay-changes`、`--to-csn`。
- **服务端**：`BACKUP SNAPSHOT TO` 在实例运行中可用（CLI 直连数据目录时会因 Fjall 独占锁失败，
  这是预期行为）。

**明确不做**：文件级目录拷贝、`pg_basebackup` 兼容、增量/差量备份、流式复制、压缩与加密、
在线恢复（恢复必须离线到空目录）。

## Capabilities

### New Capabilities

- `physical-backup`：KV 快照格式、在线备份约束、恢复原子性、变更导出/重放（PITR）。

## Impact

- `dayudb-sql::snapshot`：快照/变更文件格式、`backup` / `verify` / `restore_into` /
  `export_changes` / `replay_changes`。
- `dayudb-sql`：`BACKUP SNAPSHOT TO` 解析与执行（超级用户校验）。
- `dayudb-catalog`：`write_change_entry`（重放时补齐 CDC 历史）。
- `dayudb`：`physical_backup` / `physical_restore` / `verify_backup` / 变更导出重放。
- CLI / server：命令入口与 `command_tag`。
- 测试：`crates/dayudb/tests/physical_backup.rs`。
