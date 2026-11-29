# Proposal: 限定星号 `t.*`

## Why

ORM 与 psql 生成的查询经常写 `SELECT t.*`；当前解析器把 `t.*` 当成普通表达式，
返回 `42601`。这会让 `SELECT t.*, u.name FROM ...` 这类常见写法不可用。

## What Changes

- `SELECT`/`RETURNING` 支持 `qualifier.*`：按列限定符展开列，顺序保持来源顺序。
- 无匹配限定符返回 `42P01`（PG 的 `missing FROM-clause entry`）。
- 与 `JOIN`/别名/`RETURNING` 组合可用；`SELECT t.*, t.id` 允许重复列。

## Impact

- 受影响 capability：`sql-core`。
- 兼容性：新增语法；`SELECT *` 行为不变。
