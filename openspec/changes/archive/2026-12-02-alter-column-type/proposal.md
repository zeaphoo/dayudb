# Proposal: ALTER COLUMN TYPE

## Why

ORM 迁移改列类型时使用 `ALTER TABLE t ALTER COLUMN c TYPE ...`，当前返回
`0A000: changing a column type is not supported`。这是阶段 1 B 支柱最后一个迁移阻塞点。

## What Changes

- `ALTER TABLE t ALTER [COLUMN] c [SET DATA] TYPE <type>`：重写所有行、更新声明类型/typmod、
  重建该表全部索引，单事务内失败整体回滚。
- 转换按显式 `CAST` 语义执行；目标声明类型（`VARCHAR(n)` 等）不满足时 `22001`/`22003`。
- 主键列类型变更返回 `0A000`（行键编码会变，尚未支持）；`USING` 返回 `0A000`。

## Impact

- 受影响 capability：`sql-core`。
- 兼容性：新增语法；主键列与 `USING` 明确报错。
- 限制：生成列不重算（只保留原值）；统计信息不自动重建。
