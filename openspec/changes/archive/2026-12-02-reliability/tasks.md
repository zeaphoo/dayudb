# Tasks

- [x] 1.1 `crash_suite.rs`：子进程提交后 abort + 重启校验（10 轮）
- [x] 2.1 默认 `max_txn_age = 300s`（Options/server/cli）
- [x] 3.1 `concurrency.rs`：并发插入、唯一竞争、序列唯一
- [x] 3.2 唯一约束并发修复：跨行唯一约束串行化 + 锁后刷新快照；序列全局串行
- [x] 3.3 `scripts/release-check`
- [x] 3.4 文档：operations、phase-1 评审
- [x] 3.5 勾选路线图 3.1–3.4；`scripts/ci` 全绿；归档本 change
