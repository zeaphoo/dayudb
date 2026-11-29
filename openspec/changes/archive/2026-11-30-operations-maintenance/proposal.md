# Proposal: operations-maintenance

## Why

三件事在单机生产部署里迟早会遇到，现在都没有答案：

1. **长事务钉住 LSM 快照**：`BufferedTxn` 活多久，Fjall 的旧版本就回收不了。一个忘关的事务
   会让磁盘持续增长。
2. **每次提交一次 fsync**：并发写入时提交延迟被串行化，TPC-C 类负载吞吐上不去。
3. **变更日志只增不减**：`!chg/` 随写入线性增长，没有清理与归档手段。

## What Changes

- **`max_txn_age`**：`LockManager` 记录活跃事务的开始时间；超过上限的事务在下一条语句前
  被回滚，返回 SQLSTATE `25P03`，立即释放存储快照。
  - 配置：`Options.max_txn_age` / `Database::set_max_txn_age` / `dayudb-server --max-txn-age`。
  - 默认关闭；`0` 表示不限制。
- **组提交**：Fjall 适配器新增持久化闸门，并发提交共享一次 `persist(SyncAll)`。
  领导者只确认「开始持久化前」到达的提交，期间新到的提交等待下一轮，不会误报已落盘。
- **变更日志清理**：`prune_changes(before_csn)` 删除旧日志，并写入 CSN 水位
  `!cat/meta/csn`，避免清理 + 重启后 CSN 回退；CLI 增加 `--prune-changes --before N`。

**明确不做**：后台自动清理线程、日志归档到外部存储、物理基线备份编排（仍属后续）。

## Capabilities

### New Capabilities

（无）

### Modified Capabilities

- `transaction-isolation`：长事务上限与强制回滚。
- `change-log-and-pitr`：日志清理与 CSN 水位。

## Impact

- `dayudb-sql::txn::LockManager`：活跃事务注册表、`expired`、`active_transactions`。
- `dayudb-sql::Session`：语句前检查 `max_txn_age`，回滚并返回 `25P03`。
- `dayudb-storage-fjall`：`PersistGate` 组提交；`persist_calls()` 诊断计数。
- `dayudb-catalog`：`prune_changes`、`CSN_KEY` 水位读写。
- CLI / server：`--prune-changes`、`--before`、`--max-txn-age`。
- 测试：`crates/dayudb/tests/maintenance.rs`、`dayudb-storage-fjall` 组提交并发用例。
