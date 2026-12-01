# Proposal: SQL 标准函数体 `RETURN` 与函数选项

## Why

PG 回归语料常用 `CREATE FUNCTION ... RETURN expression`（SQL 标准写法），
而 dayudb 此前只接受 `AS '...'`；`PARALLEL SAFE`/`LEAKPROOF` 等选项也会让解析器
提前结束，报“function body is required”。这是语法兼容缺口，不是执行语义差异。

## What Changes

- 接受 `RETURN expression`，内部转换为 `SELECT expression` 的函数体。
- 接受 `PARALLEL {SAFE|UNSAFE|RESTRICTED}`、`[NOT] LEAKPROOF`、`COST n`、`ROWS n`、`WINDOW`
  选项；它们不改变单机执行语义。
- 函数重载仍不支持（同名函数 `42723`），文档明确。

## Impact

- 受影响 capability：`sql-core`。
- `test_setup` 的 `fipshash(bytea)`/`fipshash(text)` 会继续因“同名函数”报错；
  这是显式的不支持，不是解析失败。
