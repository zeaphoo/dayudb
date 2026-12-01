# Proposal: EXPLAIN VERBOSE 基础输出（A8 部分）

## Why

`EXPLAIN (VERBOSE)` 是 psql/ORM 诊断常用选项；此前直接 `0A000`。

## What Changes

- `Statement::Explain` 增加 `verbose`；
- 接受 `EXPLAIN (VERBOSE)`，在计划前输出基础 `Output:` 行；
- 不再把 `VERBOSE` 视为静默丢弃的选项。

## Impact

- 受影响 capability：`sql-core`。
- 计划树细节仍简化，不追求与 PG 完全一致。
