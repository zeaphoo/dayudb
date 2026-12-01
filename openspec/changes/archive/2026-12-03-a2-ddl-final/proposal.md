# Proposal: DDL 迁移收尾（A2）

## Why

迁移工具还会使用 `LIKE ... INCLUDING ALL`、`ATTACH/DETACH PARTITION`，并可能声明
`DEFERRABLE`。这些路径需要明确支持或明确拒绝。

## What Changes

- `CREATE TABLE ... LIKE ... INCLUDING ALL`：复制默认值、CHECK、索引/主键/唯一约束、
  identity、生成列与注释；`STATISTICS/STORAGE` 无内容可复制；未知选项 `0A000`。
- `ATTACH PARTITION`：检查父子列定义、分区类型与边界，已有越界行返回 `23514`。
- `DETACH PARTITION`：保留子表数据，仅解除分区关系。
- `DEFERRABLE`/`INITIALLY DEFERRED` 明确 `0A000`；默认 `NOT DEFERRABLE INITIALLY IMMEDIATE`
  可接受。

## Impact

- 受影响 capability：`sql-core`。
- 分区元数据格式不变；ATTACH 是 O(rows) 边界校验（仅该子表）。
