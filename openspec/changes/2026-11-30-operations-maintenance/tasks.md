# Tasks

- [x] 1.1 `LockManager` 活跃事务注册表 + `set_max_txn_age` / `expired` / `active_transactions`
- [x] 1.2 `Session` 在语句前检查超限事务：回滚并返回 `25P03`
- [x] 1.3 `Options.max_txn_age`、`Database::set_max_txn_age`、server `--max-txn-age`
- [x] 2.1 Fjall `PersistGate`：并发提交共享一次 `persist(SyncAll)`
- [x] 2.2 组提交正确性：只确认开始持久化前到达的提交；失败向等待者传播
- [x] 3.1 `catalog::prune_changes` + CSN 水位 `!cat/meta/csn`
- [x] 3.2 `Database::prune_changes` / CLI `--prune-changes --before`
- [x] 4.1 测试：长事务回滚、短事务不受影响、默认关闭、日志清理与水位
- [x] 4.2 测试：并发提交共享持久化且全部落盘
- [x] 4.3 更新 `docs/operations.md`、`docs/architecture.md`、`docs/storage-format.md`
- [x] 4.4 `cargo fmt` / `clippy -D warnings` / `cargo test --workspace` / `scripts/compat` 通过
- [x] 4.5 `openspec validate 2026-11-30-operations-maintenance --strict` 通过
