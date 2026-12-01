# Proposal: `pg_size_bytes`/`pg_size_pretty` 与 PG 对齐

## Why

首版大小函数只覆盖基本单位，`dbsize` 仍因单位边界、舍入、numeric 大值、
非法单位 DETAIL/HINT 与 `bigint` 溢出而失败。

## What Changes

- `pg_size_pretty` 按 PG 的 `10×1024` 边界与半数舍入选择单位，numeric 走整数算法；
- `pg_size_bytes` 大小写不敏感、保留非法单位原文的 DETAIL/HINT；
- 正数 ≥ 2^63 返回 `bigint out of range`；巨大指数返回 `value overflows numeric format`；
- `numeric` CAST 保留自然 scale（`10::numeric` 不补 9 位小数）。

## Impact

- 受影响 capability：`sql-core`。
- `dbsize` 上游文件整文件通过。
