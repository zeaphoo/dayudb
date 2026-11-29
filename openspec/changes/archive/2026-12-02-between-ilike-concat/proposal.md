# Proposal: BETWEEN / ILIKE / `||`

## Why

这三类写法是 ORM 与报表过滤的高频语法，当前都返回 `42601`：

- `WHERE created_at BETWEEN $1 AND $2`
- `WHERE name ILIKE 'al%'`
- `SELECT first_name || ' ' || last_name`

## What Changes

- `BETWEEN [SYMMETRIC] a AND b`、`NOT BETWEEN`，按比较语义改写（边界含等号）。
- `ILIKE` / `NOT ILIKE`：ASCII 大小写折叠后复用 LIKE 匹配；非 ASCII 行为写入文档。
- `||`：文本拼接，任一操作数为 NULL 结果为 NULL；非文本操作数返回 `42883`。
- `LIKE ... ESCAPE` 仍不支持，返回 `0A000`（此前是被静默忽略的尾部 token）。

## Impact

- 受影响 capability：`sql-core`。
- 兼容性：新增运算符与谓词；`||` 已加入词法符号表。
- 性能：`BETWEEN` 在索引列上走既有范围过滤；无新增算子。
