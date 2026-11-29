# Tasks

## 1. 参数与作用域

- [x] 1.1 新增 `dayudb-sql/src/settings.rs`：参数表、值规范化、`parse_timeout`、默认值
- [x] 1.2 `ast::SetVariable` 增加 `local` 标志；parser 记录 `SET LOCAL`（当前被丢弃）
- [x] 1.3 `Session` 增加 `local`/`tx_settings_backup`，实现 `effective()` 与白名单校验的
      `SET`/`SHOW`/`SHOW ALL`/`RESET`/`RESET ALL`
- [x] 1.4 事务边界：`BEGIN`/`begin_implicit` 快照，`COMMIT` 清空 `local`，
      `ROLLBACK`/`max_txn_age` 强杀恢复快照

## 2. 生效链路

- [x] 2.1 `dayudb-storage`：`WriteTransaction::set_durability` 默认空实现
- [x] 2.2 `dayudb-storage-fjall`：`FjallWrite` 持久性覆盖
- [x] 2.3 `BufferedTxn`：`synchronous_commit` 字段、setter、`commit_inner` 应用
- [x] 2.4 `Session` 三个提交点读取设置并写入事务（`mutate`、`commit_implicit`、`COMMIT`）
- [x] 2.5 `exec`：线程局部 deadline + `DeadlineGuard` + `check_deadline`，
      接入 `scan_table_rows`、`scan_rows`、点查分支与语句起点

## 3. 测试与文档

- [x] 3.1 `crates/dayudb/tests/settings.rs`：四类错误码、作用域、回滚、`RESET`、`SHOW`
- [x] 3.2 同文件：`synchronous_commit` 对 `persist_calls()` 的可观察影响
- [x] 3.3 同文件：`statement_timeout` 触发 `57014`，事务内超时后 `25P02`
- [x] 3.4 `crates/dayudb-server/tests/protocol.rs`：`SET` 错误经协议返回
- [x] 3.5 文档：`docs/compatibility.md` 参数表与偏离、`docs/sql-surface.md` 的
      `SET`/`SHOW`/`RESET` 行、`docs/operations.md` 的 `synchronous_commit` 说明
- [x] 3.6 勾选路线图 1.1；`scripts/ci` 全绿；归档本 change
