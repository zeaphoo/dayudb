# Proposal: CTAS 列名列表

## Why

上游 `psql_crosstab` 使用 `CREATE TABLE ctv_data (v, h, c, i, d) AS VALUES ...`，
即 CTAS 带无类型列名列表。此前解析器把 `(v, h, ...)` 当成列定义，报“expected a type name”。

## What Changes

- `CREATE TABLE [IF NOT EXISTS] name (col1, ...) AS <query>` 支持列名列表；
- 列名数量必须与查询列数一致，否则 `42601`；
- 普通 `CREATE TABLE name (col type, ...)` 路径保持不变（解析失败时回退）。

## Impact

- 受影响 capability：`sql-core`。
- 列类型仍来自查询投影；列名只重命名，不改变声明类型。
