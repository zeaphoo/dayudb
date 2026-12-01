# Proposal: 集合函数、大小函数与超大整数字面量

## Why

`pg-report` 的 `tsrf`/`dbsize`/`misc_functions` 暴露了几类独立缺口：
`generate_series` 不可用、`num_nulls`/`num_nonnulls` 缺失、`pg_size_bytes`/
`pg_size_pretty` 缺失，以及超出 `i64` 的整数字面量与 `i64::MIN` 文本转换失败。

## What Changes

- `generate_series(start, stop[, step])` 作为表达式 SRF；整数参数、步长非零、上限 100 万行。
- `num_nulls(...)` / `num_nonnulls(...)`。
- `pg_size_bytes(text)` 与 `pg_size_pretty(bigint|numeric)`；单位 bytes/kB/MB/GB/TB/PB。
- 整数字面量溢出 `i64` 时按 `NUMERIC` 解析；`'-9223372036854775808'::bigint` 正确转换。
- 无修饰符 `numeric` 的显式 CAST 保留字面量 scale（`10::numeric` 输出 `10`）。

## Impact

- 受影响 capability：`sql-core`。
- `FROM generate_series(...)` 仍未实现；错误信息与 PG 基本一致。
