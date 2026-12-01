# Proposal: `string_agg` 聚合

## Why

上游 `text`/`aggregates` 使用 `string_agg(value, delimiter)`；当前聚合白名单没有它，
语句直接报“函数不存在”，后续分组结果全部失败。

## What Changes

- 聚合白名单与 `compute_aggregates` 增加 `string_agg`；
- 忽略 NULL 值，行间使用该行对应的 delimiter；
- 支持聚合内 `ORDER BY`（沿用现有排序路径）。

## Impact

- 受影响 capability：`sql-core`。
- 不支持 `string_agg(DISTINCT ...)` 与 `ORDER BY` 之外的聚合修饰符。
