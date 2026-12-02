# Proposal: 递归 CTE（WITH RECURSIVE ... UNION [ALL]）

## Why

`WITH RECURSIVE` 是 SQL 面剩下的最大语义缺口之一：树形/图遍历（组织架构、分类、BOM）、
生成序列，以及**现代 asyncpg（≥0.30）的类型自省**都用它。当前直接报 `0A000`。

## What Changes

- `WITH RECURSIVE` 解析为可递归 CTE；执行时按「非递归项 → 迭代递归项」的不动点求值，
  支持 `UNION`（跨迭代去重）与 `UNION ALL`（不去重）。
- 递归 CTE 先物化再绑定，因此可以出现在主查询的任意位置（含子查询）。
- 迭代上限 1000 轮、累计 100 万行；超限返回 `54001`（与生成函数上限一致）。
- 明确不做（文档标注）：`INTERSECT`/`EXCEPT` 递归、递归项出现多次、递归项里对 CTE 做聚合/
  窗口、`SEARCH`/`CYCLE` 子句、CTE 内 `MATERIALIZED` 提示。

## Impact

- `crates/dayudb-sql`（parser/ast/exec）、`docs/sql-surface.md`、`docs/compatibility.md`。
- 无存储格式变化；不改变非递归 CTE 的「每次引用重新执行」语义。
