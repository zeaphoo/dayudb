# Tasks

- [x] 1.1 快照文件格式：magic/version/base_csn/条目/尾部计数 + SHA-256
- [x] 1.2 `backup`（单读快照，在线）与 `verify`
- [x] 1.3 `restore_into`（批量写入）与 `physical_restore`（临时目录 + 原子改名 + 空目录校验）
- [x] 2.1 `BACKUP SNAPSHOT TO 'file'`：解析、超级用户校验、`command_tag`、审计分类
- [x] 3.1 `export_changes`（支持 `--to-csn`）与 `replay_changes`
- [x] 3.2 重放时补齐 `!chg/` 并推进 CSN 水位
- [x] 4.1 CLI：`--physical-backup` / `--physical-restore` / `--verify-backup` /
      `--export-changes` / `--replay-changes` / `--to-csn`
- [x] 4.2 在线备份在服务端通过 SQL 执行；CLI 直连数据目录的锁冲突行为写进文档
- [x] 5.1 `crates/dayudb/tests/physical_backup.rs`：往返、在线 SQL、权限、PITR、
      `--to-csn`、损坏文件、非空目标
- [x] 5.2 更新 `docs/operations.md`、`docs/storage-format.md`、`docs/compatibility.md`、
      `PLAN.md`、`README.md`
- [x] 5.3 `cargo fmt` / `clippy -D warnings` / `cargo test --workspace` / `scripts/compat` 通过
- [x] 5.4 `openspec validate 2026-11-30-physical-backup --strict` 通过
