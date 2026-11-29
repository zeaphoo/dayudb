# Tasks

- [x] 1.1 AST `LockWait`/`TableLockMode`；parser `NOWAIT`/`SKIP LOCKED`/`LOCK TABLE`
- [x] 1.2 `LockManager::try_acquire` 与 `WriteTransaction::try_lock`
- [x] 2.1 `select()` 按等待策略加锁；`SKIP LOCKED` 先跳过再 `LIMIT`
- [x] 2.2 `LOCK TABLE` 表级锁与 8 种模式映射
- [x] 2.3 修复 `ORDER BY` 排序时行键未同步重排
- [x] 3.1 `crates/dayudb/tests/locks.rs`（3 例）
- [x] 3.2 文档：`sql-surface`、`compatibility`
- [x] 3.3 勾选路线图 2.7/2.8；`scripts/ci` 全绿；归档本 change
