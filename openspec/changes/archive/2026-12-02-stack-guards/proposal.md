# Proposal: 栈深度与数值溢出守卫

## Why

用 PostgreSQL 18.6 回归语料做 report-only 时发现：深层 JSON、递归 SQL 函数、深层括号
会让 **整个服务器进程栈溢出 abort**；`-(-2^63)` 与超大 interval 字面量会让连接线程 panic。
一个查询不应能杀死数据库。

## What Changes

- 查询/函数递归深度上限 64，超限返回 `54001`（与 PG 文案 `stack depth limit exceeded` 一致）。
- SQL 表达式/查询嵌套深度上限 64（解析阶段 `54001`）。
- JSON 解析嵌套上限 1000（`54001`）。
- `i64::MIN` 取负 → `22003`；interval 数值溢出 → `22007`（全部 `checked_*`）。

## Impact

- 受影响 capability：`sql-core`。
- 兼容性：极深嵌套与越界数值从 panic/abort 变为明确 SQLSTATE；正常查询不受影响。
- 附带收益：`infinite_recurse` 上游回归文件现在可以整文件通过。
