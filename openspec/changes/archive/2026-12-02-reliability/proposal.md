# Proposal: 可靠性门禁（崩溃套件 / 默认护栏 / 并发不变量 / release-check）

## Why

阶段 1 的 D 支柱（路线图 3.1–3.4）要求：崩溃可恢复、长事务默认有上限、并发不变量成立、
一条命令给出发布结论。此前只有零散测试，没有门禁。

## What Changes

- `crates/dayudb/tests/crash_suite.rs`：子进程在提交后 abort（模拟掉电），父进程重开校验
  数据可读、行数与内容一致、可继续写入；重复 10 轮。
- `Options::default()` 与 server/cli 的 `max_txn_age` 默认 300 秒；`0` 关闭。
- `crates/dayudb/tests/concurrency.rs`：并发插入、唯一约束竞争、序列唯一性。
- 修复并发下唯一约束失效：有跨行唯一约束时写事务串行化并在锁后刷新快照。
- 序列分配改为全局串行（此前按会话加锁，跨会话会 `Storage(Conflict)`）。
- `scripts/release-check`：fmt/clippy/测试、全量 compat、性能基线、崩溃套件、openspec。

## Impact

- 受影响 capability：`storage-engine`、`transaction-isolation`。
- 兼容性：唯一约束在并发下更严格（此前可能重复写入）；长事务默认 5 分钟被回收。
- 限制：崩溃套件覆盖“提交后掉电”，未覆盖 kill -9 / 截断 journal / 磁盘满。
