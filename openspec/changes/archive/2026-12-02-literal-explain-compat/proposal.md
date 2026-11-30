# Proposal: 类型字面量与 EXPLAIN 选项

## Why

PG 18.6 回归报告显示两类最高频的语法缺口：

- 2256 次 `only a single SQL statement is supported`：`bool 't'`、`int2 '1'` 等
  `type 'literal'` 写法；
- 1634 次 `EXPLAIN options are not supported`：`EXPLAIN (COSTS OFF)` 等。

这两类都是纯语法/输出层缺口，补齐后可以消掉近 4000 条错误。

## What Changes

- `type 'literal'`：支持 `bool/boolean`、`int2/smallint`、`int4/int/integer`、`int8/bigint`、
  `float4/real`、`float8`、`numeric/decimal`、`text/name`、`varchar`、`char/bpchar`、
  `uuid`、`json/jsonb`、日期时间/interval/bytea；带修饰符（`varchar(3)`）走显式 CAST。
  `numeric '1.50'` 保留字面量 scale。
- `EXPLAIN [(ANALYZE|COSTS|FORMAT TEXT|BUFFERS|TIMING|SUMMARY|SETTINGS|WAL|...)]`：
  `COSTS OFF` 省略 cost/rows；`VERBOSE` 仍 `0A000`。
- `getdatabaseencoding()` → `UTF8`。
- `UNLOGGED TABLE` 按普通表处理（Fjall 无 WAL 区分），文档标注语义差异。

## Impact

- 受影响 capability：`sql-core`。
- 兼容性：新增语法；`UNLOGGED` 的崩溃语义与 PG 不同（不自动清空）。
- 回归：上游 `boolean`/`int2`/`int4` 等文件的错误数应显著下降。
