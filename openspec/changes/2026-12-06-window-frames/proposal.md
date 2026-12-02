# Proposal: 窗口帧子句（ROWS / RANGE / GROUPS）

## Why

窗口函数已经支持 `PARTITION BY` / `ORDER BY` 与默认帧（`RANGE UNBOUNDED PRECEDING .. CURRENT ROW`），
但显式帧子句返回 `0A000`。移动平均、累计 Top-N、分组前后窗口等常见分析查询都依赖它。

## What Changes

- 支持 `{ROWS|RANGE|GROUPS} <bound>` 与 `{...} BETWEEN <bound> AND <bound>`：
  `UNBOUNDED PRECEDING`、`n PRECEDING`、`CURRENT ROW`、`n FOLLOWING`、`UNBOUNDED FOLLOWING`。
- `ROWS`：物理行偏移；`RANGE`：按 ORDER BY 键值偏移（数值键 + 整数字面量，v1）；
  `GROUPS`：按 peer 组偏移。
- PHP 非法组合在解析期报 `42P20`（起点 `UNBOUNDED FOLLOWING`、终点 `UNBOUNDED PRECEDING`、
  `BETWEEN n FOLLOWING AND CURRENT ROW/n PRECEDING`）。
- 明确不做（文档）：`RANGE` 的 interval/date 偏移（`0A000`）、`EXCLUDE` 子句、`FILTER`。

## Impact

- `crates/dayudb-sql`（ast/parser/exec）、`docs/sql-surface.md`、`docs/compatibility.md`。
- 帧只影响聚合窗口；`row_number/rank/dense_rank` 忽略帧（PG 同）。
