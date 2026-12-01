# Proposal: 无主键表的备份、重放与冲突处理

## Why

隐藏 rowid 的第一阶段只覆盖了建表与增删改查。备份/恢复、CDC 重放与
`ON CONFLICT`/`MERGE` 等路径尚未有回归，无法证明 rowid 计数器与行数据始终一致。

## What Changes

- 补齐无主键表的逻辑 dump/restore、物理快照、CDC 重放测试；
- 验证 `ON CONFLICT` 基于唯一索引的 `DO NOTHING`/`DO UPDATE`；
- 验证 `MERGE` 在全表匹配（无主键）下的行为；
- 验证触发器、视图、`EXPLAIN` 不泄漏 rowid；
- 增加无主键表崩溃恢复测试。

## Impact

- 受影响 capability：`sql-core`、`storage-engine`。
- 无新语法；逻辑 dump 仍重新分配 rowid，物理快照/CDC 保留计数器。
