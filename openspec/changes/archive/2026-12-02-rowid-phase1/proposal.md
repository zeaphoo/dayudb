# Proposal: 无主键表（隐藏 rowid）— 阶段 1

## Why

`test_setup` 与大量真实 schema 卡在 `tables without PRIMARY KEY are not supported`。
设计提案见 `2026-12-02-rowid-tables`；本 change 落地第一阶段：建表、插入、更新、删除、
索引/唯一约束、TRUNCATE/DROP、COPY、并发插入。

## What Changes

- `CREATE TABLE` 允许无主键；为每张无主键表初始化 `!cat/rid/<table>` 计数器。
- 行键改为 `row_prefix + encode_key([rowid])`；rowid 为表内单调 `i64`，不暴露给 `SELECT *`。
- 无主键表写入持有表级排他锁，计数器在同一事务内读-改-写。
- `UPDATE`/`DELETE` 行键不变；索引/唯一索引/部分索引沿用“行键后缀”。
- `TRUNCATE` 重置计数器；`DROP TABLE` 删除计数器。
- 分区表无主键仍返回 `0A000`（阶段 2 再支持）。
- 不提供 `ctid`；文档标注。

## Impact

- 受影响 capability：`sql-core`、`storage-engine`。
- 兼容性：删除 `0A000` 限制；旧表（都有主键）不受影响，无元数据版本变化。
- 并发：同一无主键表的 INSERT 串行化，避免计数器竞争。
