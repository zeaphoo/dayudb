# Proposal: 非递归 CTE

## Why

`WITH ... AS (...)` 目前返回 `42601: expected a SQL statement`。ORM 与报表查询里
CTE 很常见（分页去重、先过滤再聚合）。dayudb 已有派生表（`TableRef::Derived`），
非递归 CTE 可以改写为派生表复用现有执行路径。

## What Changes

- 支持 `WITH [RECURSIVE] name [(cols)] AS [NOT MATERIALIZED] (query), ... SELECT ...`。
- 非递归 CTE 改写成派生表；**每次都重新执行**（与 PG12+ 内联语义一致），
  因此同一条查询多次引用会让 CTE 查询执行多次。
- `WITH RECURSIVE` 与 `AS MATERIALIZED` 返回 `0A000`；`AS NOT MATERIALIZED` 接受。
- CTE 列别名 `(a, b)` 按位置重命名结果列；数量不匹配 `42601`。
- 自引用（`WITH c AS (SELECT * FROM c)`）返回 `42P01`（PG 无 `RECURSIVE` 时同样报不存在）。
- `WITH ... SELECT` 支持出现在顶层与派生表/子查询中；`WITH ... INSERT/UPDATE/DELETE`
  仍返回 `42601`。

## Impact

- 受影响 capability：`sql-core`。
- 兼容性：新增语法；每次引用重新执行这一点写入文档。
